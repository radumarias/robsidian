//! The storage conformance suite (feature `test-util`): one set of cases written only
//! against [`Storage`] and a [`Fixture`], run natively and in a browser.
//!
//! Each case is a plain async function. It returns [`Outcome::Skip`] only for a
//! capability that is off; required behaviour never skips. The cases use no Robsidian
//! type beyond the storage shape, so rencfs (E-07b) can copy them.
//!
//! ```ignore
//! // One #[test] natively, one #[wasm_bindgen_test] on Wasm, per case:
//! robsidian_core::storage_conformance!(memory_like_browser, async {
//!     MemoryFixture::new(env(), MemoryOptions::default())
//! });
//! ```
//!
//! [`differential`] runs seeded random operations against a backend and against
//! [`MemoryStorage::like`] its flags, and compares them after every step.

use core::fmt::Debug;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::{
    BatchOp, BatchResult, DirEntry, EntryKind, FileStat, MemoryOptions, MemoryStorage, OpenMode,
    Storage, StorageCaps, StorageError, StorageErrorKind, StorageEvent, WriteCondition,
};
use crate::api::{Timestamp, VaultPath};
use crate::env::{BoxFuture, BoxStream, Env, MaybeSend, MaybeSync};

#[cfg(not(target_family = "wasm"))]
pub use futures_executor::block_on;

/// What a case needs from the backend under test.
pub trait Fixture: MaybeSend + MaybeSync {
    /// The handle under test.
    fn storage(&self) -> Arc<dyn Storage>;

    /// Closes the handle and opens a fresh one on the same data, which becomes
    /// [`storage`](Fixture::storage). `None` when the backend cannot be reopened.
    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>>;

    /// A second writer the storage counts as outside, or `None`.
    fn outside(&self) -> Option<Arc<dyn Storage>>;

    /// Waits until watch events for changes already made have arrived. Default: nothing.
    fn settle(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    /// Releases what the fixture holds (a temporary folder, an OPFS directory). Default:
    /// nothing.
    fn cleanup(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// How a case ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every check held.
    Pass,
    /// A capability the case needs is off.
    Skip(&'static str),
    /// A check failed.
    Fail(String),
}

/// One case.
pub type Case = for<'a> fn(&'a dyn Fixture) -> BoxFuture<'a, Outcome>;

/// Builds a fixture, runs one case on it, cleans up, and panics on a failure.
///
/// # Panics
///
/// When the case fails.
pub async fn run_one<F: Fixture>(case: Case, fixture: impl Future<Output = F>) {
    let fixture = fixture.await;
    let outcome = case(&fixture).await;
    fixture.cleanup().await;
    match outcome {
        Outcome::Pass | Outcome::Skip(_) => {}
        Outcome::Fail(why) => panic!("{why}"),
    }
}

/// Defines a module `$name` with one test per conformance case, each on a fixture from
/// `$make`, an expression giving a future of a [`Fixture`] (evaluated once per case).
/// Natively the tests are `#[test]`s run with `block_on`; on Wasm they are
/// `#[wasm_bindgen_test]`s, so the test crate depends on `wasm-bindgen-test`.
#[macro_export]
macro_rules! storage_conformance {
    ($name:ident, $make:expr) => {
        $crate::__storage_cases!(__storage_tests!($name, $make));
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __storage_tests {
    ($name:ident, $make:expr; $($case:ident),* $(,)?) => {
        mod $name {
            #[allow(unused_imports)]
            use super::*;
            $(
                #[cfg(not(target_family = "wasm"))]
                #[test]
                fn $case() {
                    $crate::storage::conformance::block_on($crate::storage::conformance::run_one(
                        $crate::storage::conformance::cases::$case,
                        $make,
                    ));
                }

                #[cfg(target_family = "wasm")]
                #[wasm_bindgen_test::wasm_bindgen_test]
                async fn $case() {
                    $crate::storage::conformance::run_one(
                        $crate::storage::conformance::cases::$case,
                        $make,
                    )
                    .await;
                }
            )*
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __storage_define_cases {
    (; $($case:ident),* $(,)?) => {
        /// Each case as a [`Case`], by name.
        pub mod cases {
            use super::{BoxFuture, Fixture, Outcome, finish};
            $(
                #[doc = concat!("The `", stringify!($case), "` case.")]
                pub fn $case(fixture: &dyn Fixture) -> BoxFuture<'_, Outcome> {
                    Box::pin(async move { finish(super::$case(fixture).await) })
                }
            )*
        }

        /// Every case, by name.
        pub const CASES: &[(&str, Case)] = &[$((stringify!($case), cases::$case)),*];
    };
}

/// The one list of cases, handed to `$callback!(args; case, case, ...)`.
#[doc(hidden)]
#[macro_export]
macro_rules! __storage_cases {
    ($callback:ident ! ( $($args:tt)* )) => {
        $crate::$callback!(
            $($args)*;
            caps_match_methods,
            empty_file,
            one_byte,
            large_file,
            every_byte_value,
            text_bytes_unchanged,
            read_range,
            read_ranges,
            create_new_on_existing,
            unchanged_stale_conflicts,
            versions_differ_within_a_millisecond,
            unchanged_on_deleted_conflicts,
            write_errors,
            read_errors,
            dropped_write_future,
            reader_during_large_write,
            dropped_writer_leaves_nothing,
            writer_commit,
            nfc_and_nfd,
            case_variants,
            case_only_rename,
            length_limits,
            odd_names,
            rename_file,
            rename_over_file,
            rename_folder_keeps_identity,
            rename_onto_folder,
            rename_into_own_subtree,
            rename_missing,
            rename_to_itself,
            remove_file_errors,
            remove_dir,
            create_dir_all,
            stat_under_file,
            list_levels_agree,
            list_errors,
            no_temp_files,
            batch_in_order,
            batch_failure,
            batch_keeps_modified,
            watch_outside,
            persistence,
            errors_hide_paths,
            close,
            random_access,
        );
    };
}

crate::__storage_cases!(__storage_define_cases!());

// ---- Helpers ----

type R = Result<(), Outcome>;

fn finish(result: R) -> Outcome {
    result.err().unwrap_or(Outcome::Pass)
}

macro_rules! ensure {
    ($cond:expr, $($fmt:tt)+) => {
        if !$cond {
            return Err(Outcome::Fail(format!($($fmt)+)));
        }
    };
}

fn skip(why: &'static str) -> R {
    Err(Outcome::Skip(why))
}

fn p(s: &str) -> VaultPath {
    VaultPath::new(s).unwrap_or_else(|_| panic!("a valid test path: {s:?}"))
}

fn ok<T>(result: Result<T, StorageError>, what: &str) -> Result<T, Outcome> {
    result.map_err(|e| Outcome::Fail(format!("{what}: unexpected error {:?}", e.kind)))
}

fn want<T: Debug>(result: Result<T, StorageError>, kind: StorageErrorKind, what: &str) -> R {
    match result {
        Err(e) if e.kind == kind => Ok(()),
        Err(e) => Err(Outcome::Fail(format!(
            "{what}: expected {kind:?}, got {:?}",
            e.kind
        ))),
        Ok(v) => Err(Outcome::Fail(format!(
            "{what}: expected {kind:?}, got Ok({v:?})"
        ))),
    }
}

async fn put(s: &dyn Storage, path: &str, data: &[u8]) -> Result<FileStat, Outcome> {
    ok(
        s.write(&p(path), data.to_vec(), WriteCondition::Any).await,
        &format!("write {path}"),
    )
}

async fn mkdir(s: &dyn Storage, path: &str) -> R {
    ok(
        s.create_dir_all(&p(path)).await,
        &format!("create_dir_all {path}"),
    )
}

async fn get(s: &dyn Storage, path: &str) -> Result<Vec<u8>, Outcome> {
    ok(s.read(&p(path)).await, &format!("read {path}"))
}

async fn stat(s: &dyn Storage, path: &str) -> Result<Option<FileStat>, Outcome> {
    ok(s.stat(&p(path)).await, &format!("stat {path}"))
}

async fn exists(s: &dyn Storage, path: &str) -> Result<bool, Outcome> {
    Ok(stat(s, path).await?.is_some())
}

/// Every entry, recursively, by stored path.
async fn tree(s: &dyn Storage) -> Result<BTreeMap<String, FileStat>, Outcome> {
    let entries = ok(s.list(None, true).await, "list everything")?;
    Ok(entries
        .into_iter()
        .map(|e| (e.path.as_str().to_owned(), e.stat))
        .collect())
}

fn pattern(len: usize, salt: u8) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i * 31 + usize::from(salt)) % 251).unwrap_or(0))
        .collect()
}

/// Polls a future once with a waker that does nothing.
fn poll_once<F: Future + ?Sized>(future: Pin<&mut F>) -> Option<F::Output> {
    let mut cx = Context::from_waker(Waker::noop());
    match future.poll(&mut cx) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// Every event that has arrived, without waiting.
fn drain(stream: &mut BoxStream<'static, StorageEvent>) -> Vec<StorageEvent> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut events = Vec::new();
    while let Poll::Ready(Some(event)) = stream.as_mut().poll_next(&mut cx) {
        events.push(event);
    }
    events
}

const CHUNK: usize = 256 * 1024;

// ---- Cases ----

async fn caps_match_methods(f: &dyn Fixture) -> R {
    let s = f.storage();
    let caps = s.caps();
    ensure!(
        caps.watch == s.watch().is_some(),
        "watch() must return a stream exactly when caps().watch"
    );
    ensure!(caps.max_name_bytes > 0, "max_name_bytes is 0");
    ensure!(
        caps.max_path_bytes >= caps.max_name_bytes,
        "max_path_bytes is below max_name_bytes"
    );
    ensure!(
        !caps.durable || caps.persistent,
        "durable but not persistent"
    );
    Ok(())
}

async fn round_trip(f: &dyn Fixture, name: &str, data: &[u8]) -> R {
    let s = f.storage();
    let written = put(&*s, name, data).await?;
    ensure!(written.kind == EntryKind::File, "{name}: written kind");
    ensure!(written.size == data.len() as u64, "{name}: written size");
    let now = stat(&*s, name).await?;
    ensure!(
        now.as_ref() == Some(&written),
        "{name}: stat differs from the write's"
    );
    ensure!(get(&*s, name).await? == data, "{name}: bytes differ");
    Ok(())
}

async fn empty_file(f: &dyn Fixture) -> R {
    round_trip(f, "empty.md", b"").await?;
    let listed = tree(&*f.storage()).await?;
    ensure!(
        listed.get("empty.md").map(|s| s.size) == Some(0),
        "an empty file is listed with size 0"
    );
    Ok(())
}

async fn one_byte(f: &dyn Fixture) -> R {
    round_trip(f, "one", b"\x42").await
}

async fn large_file(f: &dyn Fixture) -> R {
    let data = pattern(10 * 1024 * 1024 + 17, 3);
    round_trip(f, "large.bin", &data).await
}

async fn every_byte_value(f: &dyn Fixture) -> R {
    let data: Vec<u8> = (0..3 * 256)
        .map(|i| u8::try_from(i % 256).unwrap_or(0))
        .collect();
    round_trip(f, "bytes.bin", &data).await
}

async fn text_bytes_unchanged(f: &dyn Fixture) -> R {
    round_trip(
        f,
        "text.md",
        b"\xEF\xBB\xBF# Title\r\nline\r\n\r\nmixed\nends \xFF\xFE\x80 invalid\x00 \t  ",
    )
    .await
}

/// `read_ranges` is `read_range` for each read: the bytes of the successes in one buffer, and a
/// missing file or a folder fails its own entry only (P5-09g).
async fn read_ranges(f: &dyn Fixture) -> R {
    let s = f.storage();
    let big = pattern(2 * CHUNK + 77, 4);
    put(&*s, "one.md", b"hello").await?;
    put(&*s, "big.bin", &big).await?;
    put(&*s, "empty.md", b"").await?;
    mkdir(&*s, "dir").await?;
    mkdir(&*s, "sub/deep").await?;
    put(&*s, "sub/deep/x.md", b"nested").await?;
    put(&*s, "sub/deep/y.md", b"also nested").await?;
    let reads = [
        (p("sub/deep/x.md"), 2, 3),
        (p("sub/deep/y.md"), 0, 100),
        (p("sub/deep/gone.md"), 0, 4),
        (p("sub/nope/x.md"), 0, 4),
        (p("one.md/under"), 0, 4),
        (p("big.bin"), 2 * CHUNK as u64 + 70, 20),
        (p("one.md"), 1, 3),
        (p("nope"), 0, 4),
        (p("big.bin"), CHUNK as u64 - 2, 5),
        (p("dir"), 0, 4),
        (p("empty.md"), 0, 9),
        (p("one.md"), 99, 3),
        (p("one.md"), 0, 100),
    ];
    let (bytes, results) = s.read_ranges(&reads).await;
    ensure!(results.len() == reads.len(), "one result for each read");
    let mut expected: Vec<u8> = Vec::new();
    let mut lens = Vec::new();
    for (path, offset, len) in &reads {
        match s.read_range(path, *offset, *len).await {
            Ok(data) => {
                lens.push(Some(data.len()));
                expected.extend(data);
            }
            Err(_) => lens.push(None),
        }
    }
    ensure!(
        bytes == expected,
        "the bytes are the reads', one after another"
    );
    for (i, (got, want_len)) in results.iter().zip(&lens).enumerate() {
        ensure!(
            got.as_ref().ok().map(|n| *n as usize) == *want_len,
            "read {i}: {got:?}, expected {want_len:?}"
        );
    }
    let kind_of = |name: &str| {
        let i = reads
            .iter()
            .position(|(path, ..)| path == &p(name))
            .unwrap_or(0);
        results[i].as_ref().err().map(|e| e.kind)
    };
    for missing in ["nope", "sub/deep/gone.md", "sub/nope/x.md", "one.md/under"] {
        ensure!(
            kind_of(missing) == Some(StorageErrorKind::NotFound),
            "{missing}: a missing file fails its own entry"
        );
    }
    ensure!(
        kind_of("dir") == Some(StorageErrorKind::IsADirectory),
        "a folder fails its own entry"
    );
    ensure!(
        bytes.starts_with(b"ste"),
        "the first read comes first: {bytes:?}"
    );
    Ok(())
}

async fn read_range(f: &dyn Fixture) -> R {
    let s = f.storage();
    let data = pattern(3 * CHUNK + 123, 9);
    put(&*s, "range.bin", &data).await?;
    let size = data.len() as u64;
    let path = p("range.bin");
    for (offset, len) in [
        (0, 10),
        (100, 50),
        (CHUNK as u64 - 5, 10),
        (2 * CHUNK as u64 - 1, CHUNK as u64 + 2),
        (0, size),
        (size - 3, 10),
        (size, 5),
        (size + 10, 5),
        (5, 0),
        (7, u64::MAX),
    ] {
        let got = ok(s.read_range(&path, offset, len).await, "read_range")?;
        let start = usize::try_from(offset.min(size)).unwrap_or(0);
        let end = usize::try_from(offset.saturating_add(len).min(size)).unwrap_or(0);
        let expected = &data[start..end.max(start)];
        ensure!(
            got == expected,
            "read_range({offset}, {len}): {} bytes, expected {}",
            got.len(),
            expected.len()
        );
    }
    want(
        s.read_range(&p("nope"), 0, 1).await,
        StorageErrorKind::NotFound,
        "read_range missing",
    )?;
    mkdir(&*s, "dir").await?;
    want(
        s.read_range(&p("dir"), 0, 1).await,
        StorageErrorKind::IsADirectory,
        "read_range on a folder",
    )
}

async fn create_new_on_existing(f: &dyn Fixture) -> R {
    let s = f.storage();
    let path = p("new.md");
    ok(
        s.write(&path, b"first".to_vec(), WriteCondition::CreateNew)
            .await,
        "create",
    )?;
    want(
        s.write(&path, b"second".to_vec(), WriteCondition::CreateNew)
            .await,
        StorageErrorKind::AlreadyExists,
        "CreateNew on a file",
    )?;
    ensure!(
        get(&*s, "new.md").await? == b"first",
        "a refused write changed the file"
    );
    mkdir(&*s, "folder").await?;
    want(
        s.write(&p("folder"), b"x".to_vec(), WriteCondition::CreateNew)
            .await,
        StorageErrorKind::AlreadyExists,
        "CreateNew on a folder",
    )
}

async fn unchanged_stale_conflicts(f: &dyn Fixture) -> R {
    let s = f.storage();
    let path = p("c.md");
    let first = put(&*s, "c.md", b"one").await?;
    let second = put(&*s, "c.md", b"two!").await?;
    want(
        s.write(&path, b"three".to_vec(), WriteCondition::Unchanged(first))
            .await,
        StorageErrorKind::Conflict,
        "Unchanged with a stale stat",
    )?;
    ensure!(
        get(&*s, "c.md").await? == b"two!",
        "a refused write changed the file"
    );
    let third = ok(
        s.write(&path, b"three".to_vec(), WriteCondition::Unchanged(second))
            .await,
        "Unchanged with the current stat",
    )?;
    ensure!(
        get(&*s, "c.md").await? == b"three",
        "the conditional write was lost"
    );
    ensure!(
        stat(&*s, "c.md").await?.as_ref() == Some(&third),
        "stat after the write"
    );
    Ok(())
}

async fn versions_differ_within_a_millisecond(f: &dyn Fixture) -> R {
    let s = f.storage();
    let first = put(&*s, "v.md", b"aaaa").await?;
    let second = put(&*s, "v.md", b"bbbb").await?;
    if first.version.is_none() || second.version.is_none() {
        return skip("the backend gives no version");
    }
    ensure!(
        first.version != second.version,
        "two writes gave the same version"
    );
    want(
        s.write(
            &p("v.md"),
            b"cccc".to_vec(),
            WriteCondition::Unchanged(first),
        )
        .await,
        StorageErrorKind::Conflict,
        "Unchanged after a same-size write",
    )
}

async fn unchanged_on_deleted_conflicts(f: &dyn Fixture) -> R {
    let s = f.storage();
    let written = put(&*s, "gone.md", b"x").await?;
    ok(s.remove_file(&p("gone.md")).await, "remove")?;
    want(
        s.write(
            &p("gone.md"),
            b"y".to_vec(),
            WriteCondition::Unchanged(written),
        )
        .await,
        StorageErrorKind::Conflict,
        "Unchanged on a removed file",
    )?;
    ensure!(
        !exists(&*s, "gone.md").await?,
        "a refused write created the file"
    );
    Ok(())
}

async fn write_errors(f: &dyn Fixture) -> R {
    let s = f.storage();
    want(
        s.write(&p("missing/x.md"), b"x".to_vec(), WriteCondition::Any)
            .await,
        StorageErrorKind::NotFound,
        "write under a missing folder",
    )?;
    put(&*s, "file", b"x").await?;
    want(
        s.write(&p("file/x.md"), b"x".to_vec(), WriteCondition::Any)
            .await,
        StorageErrorKind::NotADirectory,
        "write under a file",
    )?;
    mkdir(&*s, "dir").await?;
    want(
        s.write(&p("dir"), b"x".to_vec(), WriteCondition::Any).await,
        StorageErrorKind::IsADirectory,
        "write onto a folder",
    )?;
    ensure!(!exists(&*s, "missing").await?, "a write created a parent");
    Ok(())
}

async fn read_errors(f: &dyn Fixture) -> R {
    let s = f.storage();
    want(
        s.read(&p("nope.md")).await,
        StorageErrorKind::NotFound,
        "read missing",
    )?;
    mkdir(&*s, "dir").await?;
    want(
        s.read(&p("dir")).await,
        StorageErrorKind::IsADirectory,
        "read a folder",
    )?;
    put(&*s, "file", b"x").await?;
    want(
        s.read(&p("file/x")).await,
        StorageErrorKind::NotFound,
        "read under a file",
    )
}

async fn dropped_write_future(f: &dyn Fixture) -> R {
    let s = f.storage();
    let path = p("drop.md");
    let old = b"old bytes".to_vec();
    let new = pattern(3 * CHUNK, 1);
    put(&*s, "drop.md", &old).await?;
    drop(s.write(&path, new.clone(), WriteCondition::Any));
    ensure!(
        get(&*s, "drop.md").await? == old,
        "a write never polled changed the file"
    );
    {
        let mut future = s.write(&path, new.clone(), WriteCondition::Any);
        let _ = poll_once(future.as_mut());
    }
    let now = get(&*s, "drop.md").await?;
    ensure!(
        now == old || now == new,
        "a dropped write left a mix of old and new bytes"
    );
    let size = stat(&*s, "drop.md").await?.map(|st| st.size);
    ensure!(
        size == Some(now.len() as u64),
        "stat and read disagree after a dropped write"
    );
    Ok(())
}

async fn reader_during_large_write(f: &dyn Fixture) -> R {
    let s = f.storage();
    let path = p("big.bin");
    let old = pattern(1000, 2);
    let new = pattern(10 * 1024 * 1024, 5);
    put(&*s, "big.bin", &old).await?;
    let mut future = s.write(&path, new.clone(), WriteCondition::Any);
    let done = poll_once(future.as_mut());
    let seen = get(&*s, "big.bin").await?;
    ensure!(
        seen == old || seen == new,
        "a reader saw a mix of old and new bytes"
    );
    match done {
        Some(result) => {
            ok(result, "the large write")?;
        }
        None => {
            ok(future.await, "the large write")?;
        }
    }
    ensure!(
        get(&*s, "big.bin").await? == new,
        "the large write was lost"
    );
    Ok(())
}

async fn dropped_writer_leaves_nothing(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "keep.md", b"keep").await?;
    let before = tree(&*s).await?;
    {
        let path = p("staged.bin");
        let mut writer = ok(
            s.create_writer(&path, WriteCondition::Any, None).await,
            "create_writer",
        )?;
        let piece = pattern(700 * 1024, 4);
        for _ in 0..8 {
            ok(writer.write(&piece).await, "writer.write")?;
        }
        ensure!(
            !exists(&*s, "staged.bin").await?,
            "staged bytes are visible before commit"
        );
    }
    ensure!(
        tree(&*s).await? == before,
        "a dropped writer left something in list"
    );
    if let Some(s) = f.reopen().await {
        let after: BTreeMap<_, _> = tree(&*s)
            .await?
            .into_iter()
            .map(|(k, st)| (k, (st.kind, st.size)))
            .collect();
        let before: BTreeMap<_, _> = before
            .into_iter()
            .map(|(k, st)| (k, (st.kind, st.size)))
            .collect();
        ensure!(
            after == before,
            "a dropped writer left something after reopen"
        );
    }
    Ok(())
}

async fn writer_commit(f: &dyn Fixture) -> R {
    let s = f.storage();
    let when = Timestamp::from_millis(1_600_000_000_123);
    let path = p("w.bin");
    let piece = pattern(700 * 1024 + 3, 6);
    let mut writer = ok(
        s.create_writer(&path, WriteCondition::CreateNew, Some(when))
            .await,
        "create_writer",
    )?;
    let mut expected = Vec::new();
    for _ in 0..8 {
        ok(writer.write(&piece).await, "writer.write")?;
        expected.extend_from_slice(&piece);
    }
    ok(writer.write(b"tail").await, "writer.write")?;
    expected.extend_from_slice(b"tail");
    ensure!(
        !exists(&*s, "w.bin").await?,
        "staged bytes are visible before commit"
    );
    ensure!(
        !tree(&*s).await?.contains_key("w.bin"),
        "staged bytes are listed before commit"
    );
    let committed = ok(writer.commit().await, "commit")?;
    ensure!(committed.size == expected.len() as u64, "committed size");
    ensure!(committed.modified == when, "commit did not keep `modified`");
    ensure!(
        get(&*s, "w.bin").await? == expected,
        "committed bytes differ"
    );

    // The condition is checked at commit.
    let stale = committed;
    put(&*s, "w.bin", b"changed meanwhile").await?;
    let mut writer = ok(
        s.create_writer(&path, WriteCondition::Unchanged(stale), None)
            .await,
        "create_writer",
    )?;
    ok(writer.write(&piece).await, "writer.write")?;
    want(
        writer.commit().await,
        StorageErrorKind::Conflict,
        "commit with a stale stat",
    )?;
    ensure!(
        get(&*s, "w.bin").await? == b"changed meanwhile",
        "a refused commit changed the file"
    );
    let other = p("w2.bin");
    let mut writer = ok(
        s.create_writer(&other, WriteCondition::CreateNew, None)
            .await,
        "create_writer",
    )?;
    ok(writer.write(b"late").await, "writer.write")?;
    put(&*s, "w2.bin", b"first").await?;
    want(
        writer.commit().await,
        StorageErrorKind::AlreadyExists,
        "CreateNew commit",
    )?;
    ensure!(
        get(&*s, "w2.bin").await? == b"first",
        "a refused commit changed the file"
    );
    let names: Vec<String> = tree(&*s).await?.into_keys().collect();
    ensure!(
        names == ["w.bin", "w2.bin"],
        "list after commits: {} entries",
        names.len()
    );
    Ok(())
}

async fn nfc_and_nfd(f: &dyn Fixture) -> R {
    let s = f.storage();
    let (nfc, nfd) = ("caf\u{e9}.md", "cafe\u{301}.md");
    put(&*s, nfc, b"composed").await?;
    let listed = tree(&*s).await?;
    ensure!(
        listed.contains_key(nfc),
        "the NFC name was not kept as written"
    );
    if s.caps().normalization_sensitive {
        ok(
            s.write(&p(nfd), b"decomposed".to_vec(), WriteCondition::CreateNew)
                .await,
            "create the NFD spelling",
        )?;
        ensure!(get(&*s, nfc).await? == b"composed", "NFC file changed");
        ensure!(get(&*s, nfd).await? == b"decomposed", "NFD file differs");
        let listed = tree(&*s).await?;
        ensure!(
            listed.contains_key(nfc) && listed.contains_key(nfd) && listed.len() == 2,
            "NFC and NFD names must both be listed as written"
        );
    } else {
        ensure!(
            get(&*s, nfd).await? == b"composed",
            "lookup by the NFD spelling"
        );
        want(
            s.write(&p(nfd), b"x".to_vec(), WriteCondition::CreateNew)
                .await,
            StorageErrorKind::AlreadyExists,
            "a second entry with the same key",
        )?;
    }
    Ok(())
}

async fn case_variants(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "Note.md", b"upper").await?;
    if s.caps().case_sensitive {
        ok(
            s.write(&p("note.md"), b"lower".to_vec(), WriteCondition::CreateNew)
                .await,
            "create a case variant",
        )?;
        ensure!(get(&*s, "Note.md").await? == b"upper", "Note.md changed");
        ensure!(get(&*s, "note.md").await? == b"lower", "note.md differs");
        ensure!(
            tree(&*s).await?.len() == 2,
            "both case variants must be listed"
        );
    } else {
        ensure!(
            get(&*s, "NOTE.md").await? == b"upper",
            "lookup by another case"
        );
        want(
            s.write(&p("note.md"), b"x".to_vec(), WriteCondition::CreateNew)
                .await,
            StorageErrorKind::AlreadyExists,
            "a second entry with the same key",
        )?;
        put(&*s, "NOTE.md", b"again").await?;
        ensure!(
            get(&*s, "Note.md").await? == b"again",
            "write through another case"
        );
        ensure!(tree(&*s).await?.len() == 1, "one entry for one key");
    }
    Ok(())
}

async fn case_only_rename(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "a.md", b"a").await?;
    ok(
        s.rename(&p("a.md"), &p("A.md"), false).await,
        "case-only rename",
    )?;
    let names: Vec<String> = tree(&*s).await?.into_keys().collect();
    ensure!(
        names == ["A.md"],
        "after a case-only rename the list is {names:?}"
    );
    ensure!(
        get(&*s, "A.md").await? == b"a",
        "content after a case-only rename"
    );
    mkdir(&*s, "dir").await?;
    put(&*s, "dir/x.md", b"x").await?;
    ok(
        s.rename(&p("dir"), &p("Dir"), false).await,
        "case-only folder rename",
    )?;
    let names: Vec<String> = tree(&*s).await?.into_keys().collect();
    ensure!(
        names == ["A.md", "Dir", "Dir/x.md"],
        "after a case-only folder rename the list is {names:?}"
    );
    Ok(())
}

async fn length_limits(f: &dyn Fixture) -> R {
    let s = f.storage();
    let caps = s.caps();
    let max_name = usize::try_from(caps.max_name_bytes).unwrap_or(usize::MAX);
    let max_path = usize::try_from(caps.max_path_bytes).unwrap_or(usize::MAX);
    if max_name > 4096 || max_path > 65536 {
        return skip("no practical length limit");
    }
    put(&*s, &"n".repeat(max_name), b"x").await?;
    want(
        s.write(
            &p(&"n".repeat(max_name + 1)),
            b"x".to_vec(),
            WriteCondition::Any,
        )
        .await,
        StorageErrorKind::NameTooLong,
        "a name over max_name_bytes",
    )?;
    want(
        s.create_dir_all(&p(&"d".repeat(max_name + 1))).await,
        StorageErrorKind::NameTooLong,
        "a folder name over max_name_bytes",
    )?;
    // A path of exactly max_path_bytes: folders of `seg` bytes, then a file.
    let seg = max_name.min(100);
    let mut folders = Vec::new();
    while max_path - folders.len() * (seg + 1) > max_name {
        folders.push("s".repeat(seg));
    }
    let dir = folders.join("/");
    let used = if dir.is_empty() { 0 } else { dir.len() + 1 };
    let file = "f".repeat(max_path - used);
    let full = if dir.is_empty() {
        file.clone()
    } else {
        format!("{dir}/{file}")
    };
    if !dir.is_empty() {
        mkdir(&*s, &dir).await?;
    }
    ensure!(full.len() == max_path, "test setup: path length");
    put(&*s, &full, b"x").await?;
    let longer = format!("{full}x");
    want(
        s.write(&p(&longer), b"x".to_vec(), WriteCondition::Any)
            .await,
        StorageErrorKind::NameTooLong,
        "a path over max_path_bytes",
    )?;
    want(
        s.rename(&p(&full), &p(&longer), false).await,
        StorageErrorKind::NameTooLong,
        "a rename to a path over max_path_bytes",
    )
}

async fn odd_names(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, ".obsidian").await?;
    let names = [
        ".hidden",
        "with space.md",
        "emoji \u{1F389}.md",
        ".obsidian/app.json",
        "#tag [x] (y).md",
        " lead and trail ",
        "UPPER.MD",
    ];
    for name in names {
        put(&*s, name, name.as_bytes()).await?;
    }
    let listed = tree(&*s).await?;
    for name in names {
        ensure!(
            listed.contains_key(name),
            "{name:?} is not listed as written"
        );
        ensure!(get(&*s, name).await? == name.as_bytes(), "{name:?} content");
    }
    ensure!(listed.contains_key(".obsidian"), "dot-folders are listed");
    Ok(())
}

async fn rename_file(f: &dyn Fixture) -> R {
    let s = f.storage();
    let before = put(&*s, "a.md", b"content").await?;
    ok(s.rename(&p("a.md"), &p("b.md"), false).await, "rename")?;
    ensure!(!exists(&*s, "a.md").await?, "the old path is still there");
    ensure!(
        get(&*s, "b.md").await? == b"content",
        "content after rename"
    );
    let after = stat(&*s, "b.md")
        .await?
        .ok_or_else(|| Outcome::Fail("b.md missing".into()))?;
    if before.identity.is_some() {
        ensure!(
            after.identity == before.identity,
            "a rename changed the identity"
        );
    }
    mkdir(&*s, "into").await?;
    ok(
        s.rename(&p("b.md"), &p("into/b.md"), false).await,
        "rename into a folder",
    )?;
    ensure!(
        get(&*s, "into/b.md").await? == b"content",
        "content after a move"
    );
    Ok(())
}

async fn rename_over_file(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "a", b"A").await?;
    put(&*s, "b", b"B").await?;
    want(
        s.rename(&p("a"), &p("b"), false).await,
        StorageErrorKind::AlreadyExists,
        "rename onto a file without overwrite",
    )?;
    ensure!(
        get(&*s, "a").await? == b"A" && get(&*s, "b").await? == b"B",
        "a refused rename changed files"
    );
    ok(
        s.rename(&p("a"), &p("b"), true).await,
        "rename onto a file with overwrite",
    )?;
    ensure!(!exists(&*s, "a").await?, "the source is still there");
    ensure!(get(&*s, "b").await? == b"A", "the target was not replaced");
    Ok(())
}

async fn rename_folder_keeps_identity(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, "src/sub/empty").await?;
    put(&*s, "src/sub/deep.md", b"deep").await?;
    put(&*s, "src/top.md", b"top").await?;
    let before = tree(&*s).await?;
    ok(s.rename(&p("src"), &p("dst"), false).await, "folder rename")?;
    let after = tree(&*s).await?;
    ensure!(
        after.len() == before.len(),
        "a folder rename changed the entry count"
    );
    for (path, old) in &before {
        let moved = format!("dst{}", &path[3..]);
        let Some(new) = after.get(&moved) else {
            return Err(Outcome::Fail(format!(
                "{moved:?} missing after the folder rename"
            )));
        };
        ensure!(
            new.kind == old.kind && new.size == old.size,
            "{moved:?} changed"
        );
        if old.identity.is_some() {
            ensure!(new.identity == old.identity, "{moved:?} changed identity");
        }
    }
    ensure!(
        get(&*s, "dst/sub/deep.md").await? == b"deep",
        "content after a folder rename"
    );
    mkdir(&*s, "other").await?;
    ok(
        s.rename(&p("dst"), &p("other/dst"), false).await,
        "move a folder into another",
    )?;
    ensure!(
        get(&*s, "other/dst/top.md").await? == b"top",
        "content after a folder move"
    );
    Ok(())
}

async fn rename_onto_folder(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, "d1").await?;
    mkdir(&*s, "d2").await?;
    put(&*s, "d1/x", b"x").await?;
    put(&*s, "f", b"f").await?;
    want(
        s.rename(&p("f"), &p("d1"), true).await,
        StorageErrorKind::AlreadyExists,
        "a file onto a folder",
    )?;
    want(
        s.rename(&p("d1"), &p("d2"), true).await,
        StorageErrorKind::AlreadyExists,
        "a folder onto a folder",
    )?;
    want(
        s.rename(&p("d1"), &p("f"), true).await,
        StorageErrorKind::AlreadyExists,
        "a folder onto a file",
    )?;
    ensure!(
        get(&*s, "d1/x").await? == b"x" && get(&*s, "f").await? == b"f",
        "a refused rename changed something"
    );
    Ok(())
}

async fn rename_into_own_subtree(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, "a/b").await?;
    want(
        s.rename(&p("a"), &p("a/b/c"), false).await,
        StorageErrorKind::InvalidPath,
        "into its own subtree",
    )?;
    want(
        s.rename(&p("a"), &p("a/c"), false).await,
        StorageErrorKind::InvalidPath,
        "into itself",
    )?;
    ensure!(
        exists(&*s, "a/b").await?,
        "a refused rename changed the tree"
    );
    Ok(())
}

async fn rename_missing(f: &dyn Fixture) -> R {
    let s = f.storage();
    want(
        s.rename(&p("nope"), &p("x"), false).await,
        StorageErrorKind::NotFound,
        "missing source",
    )?;
    put(&*s, "f", b"f").await?;
    want(
        s.rename(&p("f"), &p("missing/f"), false).await,
        StorageErrorKind::NotFound,
        "missing target parent",
    )?;
    put(&*s, "g", b"g").await?;
    want(
        s.rename(&p("f"), &p("g/f"), false).await,
        StorageErrorKind::NotADirectory,
        "target parent is a file",
    )?;
    ensure!(
        get(&*s, "f").await? == b"f",
        "a refused rename moved the file"
    );
    Ok(())
}

async fn rename_to_itself(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "same.md", b"same").await?;
    ok(
        s.rename(&p("same.md"), &p("same.md"), false).await,
        "rename to itself",
    )?;
    ensure!(
        get(&*s, "same.md").await? == b"same",
        "content after a no-op rename"
    );
    Ok(())
}

async fn remove_file_errors(f: &dyn Fixture) -> R {
    let s = f.storage();
    want(
        s.remove_file(&p("nope")).await,
        StorageErrorKind::NotFound,
        "remove a missing file",
    )?;
    mkdir(&*s, "d").await?;
    want(
        s.remove_file(&p("d")).await,
        StorageErrorKind::IsADirectory,
        "remove_file on a folder",
    )?;
    put(&*s, "f", b"f").await?;
    ok(s.remove_file(&p("f")).await, "remove a file")?;
    ensure!(!exists(&*s, "f").await?, "the file is still there");
    Ok(())
}

async fn remove_dir(f: &dyn Fixture) -> R {
    let s = f.storage();
    want(
        s.remove_dir(&p("nope"), false).await,
        StorageErrorKind::NotFound,
        "remove a missing folder",
    )?;
    put(&*s, "f", b"f").await?;
    want(
        s.remove_dir(&p("f"), true).await,
        StorageErrorKind::NotADirectory,
        "remove_dir on a file",
    )?;
    mkdir(&*s, "d/sub").await?;
    put(&*s, "d/sub/x.md", b"x").await?;
    want(
        s.remove_dir(&p("d"), false).await,
        StorageErrorKind::NotEmpty,
        "remove a folder that is not empty",
    )?;
    mkdir(&*s, "e").await?;
    ok(s.remove_dir(&p("e"), false).await, "remove an empty folder")?;
    ok(
        s.remove_dir(&p("d"), true).await,
        "remove a folder recursively",
    )?;
    let names: Vec<String> = tree(&*s).await?.into_keys().collect();
    ensure!(names == ["f"], "after the removals the list is {names:?}");
    ensure!(
        !exists(&*s, "d/sub/x.md").await?,
        "a file under a removed folder"
    );
    Ok(())
}

async fn create_dir_all(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, "x/y/z").await?;
    mkdir(&*s, "x/y/z").await?;
    mkdir(&*s, "x/y").await?;
    for dir in ["x", "x/y", "x/y/z"] {
        ensure!(
            stat(&*s, dir).await?.map(|st| st.kind) == Some(EntryKind::Dir),
            "{dir} is not a folder"
        );
    }
    put(&*s, "file", b"f").await?;
    want(
        s.create_dir_all(&p("file")).await,
        StorageErrorKind::NotADirectory,
        "a file in the way",
    )?;
    want(
        s.create_dir_all(&p("file/sub")).await,
        StorageErrorKind::NotADirectory,
        "a file in the path",
    )?;
    Ok(())
}

async fn stat_under_file(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "f", b"f").await?;
    for path in ["f/x", "f/x/y", "missing/x"] {
        ensure!(stat(&*s, path).await?.is_none(), "stat {path} must be None");
    }
    Ok(())
}

async fn list_levels_agree(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, "a/b").await?;
    put(&*s, "a/b/c.md", b"c").await?;
    put(&*s, "a/d.md", b"dd").await?;
    put(&*s, "e.md", b"eee").await?;
    put(&*s, ".dot", b"").await?;
    let all = tree(&*s).await?;
    let mut walked = BTreeMap::new();
    let mut pending: Vec<Option<VaultPath>> = vec![None];
    while let Some(dir) = pending.pop() {
        let level: Vec<DirEntry> = ok(s.list(dir.as_ref(), false).await, "list one level")?;
        for entry in level {
            let parent = entry.path.parent();
            ensure!(parent == dir, "one-level list returned a deeper entry");
            if entry.stat.kind == EntryKind::Dir {
                pending.push(Some(entry.path.clone()));
            }
            walked.insert(entry.path.as_str().to_owned(), entry.stat);
        }
    }
    let shape = |m: &BTreeMap<String, FileStat>| {
        m.iter()
            .map(|(k, st)| (k.clone(), st.kind, st.size))
            .collect::<Vec<_>>()
    };
    ensure!(
        shape(&walked) == shape(&all),
        "recursive and one-level lists disagree"
    );
    let expected = [
        (".dot", EntryKind::File, 0),
        ("a", EntryKind::Dir, 0),
        ("a/b", EntryKind::Dir, 0),
        ("a/b/c.md", EntryKind::File, 1),
        ("a/d.md", EntryKind::File, 2),
        ("e.md", EntryKind::File, 3),
    ]
    .map(|(k, kind, size)| (k.to_owned(), kind, size));
    ensure!(shape(&all) == expected, "list(None, true) is wrong");
    let sub = ok(s.list(Some(&p("a/b")), true).await, "list a subfolder")?;
    ensure!(
        sub.len() == 1 && sub[0].path.as_str() == "a/b/c.md",
        "list of a subfolder holds full paths"
    );
    Ok(())
}

async fn list_errors(f: &dyn Fixture) -> R {
    let s = f.storage();
    want(
        s.list(Some(&p("nope")), false).await,
        StorageErrorKind::NotFound,
        "list a missing folder",
    )?;
    put(&*s, "f", b"f").await?;
    want(
        s.list(Some(&p("f")), true).await,
        StorageErrorKind::NotADirectory,
        "list a file",
    )?;
    ensure!(
        ok(s.list(None, false).await, "list the root")?.len() == 1,
        "the root holds one file"
    );
    Ok(())
}

async fn no_temp_files(f: &dyn Fixture) -> R {
    let s = f.storage();
    mkdir(&*s, "n").await?;
    for i in 0..40 {
        put(&*s, "n/same.md", format!("version {i}").as_bytes()).await?;
        put(&*s, &format!("n/{}.md", i % 10), &pattern(i * 100, 1)).await?;
    }
    for name in ["n/w1.bin", "n/w2.bin"] {
        let path = p(name);
        let mut writer = ok(
            s.create_writer(&path, WriteCondition::Any, None).await,
            "create_writer",
        )?;
        ok(writer.write(&pattern(5 * CHUNK, 2)).await, "writer.write")?;
        ok(writer.commit().await, "commit")?;
    }
    let names: Vec<String> = tree(&*s).await?.into_keys().collect();
    let mut expected: Vec<String> = (0..10).map(|i| format!("n/{i}.md")).collect();
    expected.extend([
        "n".into(),
        "n/same.md".into(),
        "n/w1.bin".into(),
        "n/w2.bin".into(),
    ]);
    expected.sort();
    ensure!(
        names == expected,
        "list holds {} entries, expected {}",
        names.len(),
        expected.len()
    );
    Ok(())
}

async fn batch_in_order(f: &dyn Fixture) -> R {
    let s = f.storage();
    let results = s
        .batch(vec![
            BatchOp::CreateDirAll { path: p("b") },
            BatchOp::Write {
                path: p("b/x"),
                data: b"A".to_vec(),
                when: WriteCondition::CreateNew,
                modified: None,
            },
            BatchOp::Rename {
                from: p("b/x"),
                to: p("b/y"),
                overwrite: false,
            },
            BatchOp::Write {
                path: p("b/x"),
                data: b"B".to_vec(),
                when: WriteCondition::CreateNew,
                modified: None,
            },
            BatchOp::RemoveFile { path: p("b/y") },
        ])
        .await
        .map_err(|e| Outcome::Fail(format!("batch failed at {}: {:?}", e.index, e.error.kind)))?;
    ensure!(results.len() == 5, "one result per op");
    ensure!(
        matches!(results[1], BatchResult::Written(_)),
        "a write's result"
    );
    ensure!(matches!(results[0], BatchResult::Done), "a folder's result");
    ensure!(get(&*s, "b/x").await? == b"B", "ops ran out of order");
    ensure!(!exists(&*s, "b/y").await?, "ops ran out of order");
    Ok(())
}

async fn batch_failure(f: &dyn Fixture) -> R {
    let s = f.storage();
    let write = |name: &str, data: &[u8], when| BatchOp::Write {
        path: p(name),
        data: data.to_vec(),
        when,
        modified: None,
    };
    let Err(error) = s
        .batch(vec![
            write("one", b"A", WriteCondition::Any),
            write("two", b"B", WriteCondition::Any),
            write("one", b"C", WriteCondition::CreateNew),
            write("three", b"D", WriteCondition::Any),
        ])
        .await
    else {
        return Err(Outcome::Fail("a failing batch succeeded".into()));
    };
    ensure!(
        error.index == 2,
        "the failing index is {}, expected 2",
        error.index
    );
    ensure!(
        error.error.kind == StorageErrorKind::AlreadyExists,
        "the failure's kind"
    );
    ensure!(!exists(&*s, "three").await?, "an op after the failure ran");
    if s.caps().atomic_batch {
        ensure!(!error.applied, "an atomic batch reports applied");
        ensure!(
            tree(&*s).await?.is_empty(),
            "an atomic batch left ops applied"
        );
    } else {
        ensure!(error.applied, "a non-atomic batch must report applied");
        ensure!(
            get(&*s, "one").await? == b"A" && get(&*s, "two").await? == b"B",
            "ops before the failure"
        );
    }
    Ok(())
}

async fn batch_keeps_modified(f: &dyn Fixture) -> R {
    let s = f.storage();
    let when = Timestamp::from_millis(1_500_000_000_456);
    let results = s
        .batch(vec![BatchOp::Write {
            path: p("old.md"),
            data: b"imported".to_vec(),
            when: WriteCondition::CreateNew,
            modified: Some(when),
        }])
        .await
        .map_err(|e| Outcome::Fail(format!("batch: {:?}", e.error.kind)))?;
    let Some(BatchResult::Written(written)) = results.first() else {
        return Err(Outcome::Fail("a write's result".into()));
    };
    ensure!(
        written.modified == when,
        "the batch result did not keep `modified`"
    );
    ensure!(
        stat(&*s, "old.md").await?.map(|st| st.modified) == Some(when),
        "stat did not keep `modified`"
    );
    Ok(())
}

async fn watch_outside(f: &dyn Fixture) -> R {
    let s = f.storage();
    if !s.caps().watch {
        return skip("watch is off");
    }
    let Some(outside) = f.outside() else {
        return skip("no outside writer");
    };
    let Some(mut events) = s.watch() else {
        return Err(Outcome::Fail("watch is on but watch() is None".into()));
    };
    put(&*outside, "w.md", b"w").await?;
    f.settle().await;
    let seen = drain(&mut events);
    ensure!(
        seen.iter().any(
            |e| matches!(e, StorageEvent::Changed { path } if path.as_str() == "w.md")
                || matches!(e, StorageEvent::Rescan)
        ),
        "no event for an outside write"
    );
    ok(
        outside.rename(&p("w.md"), &p("v.md"), false).await,
        "outside rename",
    )?;
    f.settle().await;
    let seen = drain(&mut events);
    let renamed = seen.iter().any(|e| matches!(e, StorageEvent::Renamed { from, to } if from.as_str() == "w.md" && to.as_str() == "v.md"));
    let pair = seen
        .iter()
        .any(|e| matches!(e, StorageEvent::Removed { path } if path.as_str() == "w.md"))
        && seen
            .iter()
            .any(|e| matches!(e, StorageEvent::Changed { path } if path.as_str() == "v.md"));
    ensure!(
        renamed || pair || seen.contains(&StorageEvent::Rescan),
        "no event for an outside rename"
    );
    ok(outside.remove_file(&p("v.md")).await, "outside remove")?;
    f.settle().await;
    let seen = drain(&mut events);
    ensure!(
        seen.iter().any(
            |e| matches!(e, StorageEvent::Removed { path } if path.as_str() == "v.md")
                || matches!(e, StorageEvent::Rescan)
        ),
        "no event for an outside remove"
    );
    Ok(())
}

async fn persistence(f: &dyn Fixture) -> R {
    let s = f.storage();
    if !s.caps().persistent {
        return skip("not persistent");
    }
    mkdir(&*s, "keep/sub").await?;
    put(&*s, "keep/sub/a.md", b"a").await?;
    put(&*s, "keep/b.bin", &pattern(CHUNK + 7, 8)).await?;
    let before = tree(&*s).await?;
    let Some(s) = f.reopen().await else {
        return Err(Outcome::Fail("a persistent backend must reopen".into()));
    };
    let after = tree(&*s).await?;
    ensure!(
        after == before,
        "entries, versions or identities changed across reopen"
    );
    ensure!(
        get(&*s, "keep/sub/a.md").await? == b"a",
        "content across reopen"
    );
    ensure!(
        get(&*s, "keep/b.bin").await? == pattern(CHUNK + 7, 8),
        "content across reopen"
    );
    Ok(())
}

async fn errors_hide_paths(f: &dyn Fixture) -> R {
    const MARK: &str = "zqMARKERqz";
    let s = f.storage();
    put(&*s, &format!("{MARK}.file"), b"x").await?;
    let mut errors: Vec<StorageError> = Vec::new();
    let mark = |rest: &str| p(&format!("{MARK}{rest}"));
    errors.extend(s.read(&mark(".missing")).await.err());
    errors.extend(
        s.write(&mark("/x"), Vec::new(), WriteCondition::Any)
            .await
            .err(),
    );
    errors.extend(s.rename(&mark(".missing"), &mark(".to"), false).await.err());
    errors.extend(s.remove_dir(&mark(".missing"), false).await.err());
    errors.extend(s.create_dir_all(&mark(".file/sub")).await.err());
    errors.extend(s.list(Some(&mark(".file")), false).await.err());
    ensure!(
        errors.len() == 6,
        "every trigger must fail; {} did",
        errors.len()
    );
    for error in &errors {
        let text = error.to_string();
        ensure!(
            !text.contains(MARK),
            "an error's Display holds the path: {text}"
        );
    }
    let batch = s
        .batch(vec![BatchOp::RemoveFile {
            path: mark(".missing"),
        }])
        .await
        .err()
        .ok_or_else(|| Outcome::Fail("a failing batch succeeded".into()))?;
    ensure!(
        !batch.to_string().contains(MARK),
        "a batch error's Display holds the path"
    );
    Ok(())
}

async fn close(f: &dyn Fixture) -> R {
    let s = f.storage();
    put(&*s, "f", b"f").await?;
    ok(s.close().await, "close")?;
    ok(s.close().await, "close twice")?;
    want(
        s.stat(&p("f")).await,
        StorageErrorKind::Closed,
        "stat after close",
    )?;
    want(
        s.read(&p("f")).await,
        StorageErrorKind::Closed,
        "read after close",
    )?;
    want(
        s.write(&p("f"), Vec::new(), WriteCondition::Any).await,
        StorageErrorKind::Closed,
        "write after close",
    )?;
    want(
        s.list(None, true).await,
        StorageErrorKind::Closed,
        "list after close",
    )?;
    want(
        s.rename(&p("f"), &p("g"), false).await,
        StorageErrorKind::Closed,
        "rename after close",
    )?;
    Ok(())
}

async fn random_access(f: &dyn Fixture) -> R {
    let s = f.storage();
    let rw = OpenMode {
        write: true,
        create: true,
        truncate: false,
    };
    if !s.caps().random_access {
        return want(
            s.open_file(&p("r.bin"), rw).await.map(|_| ()),
            StorageErrorKind::Unsupported,
            "open_file without random_access",
        );
    }
    want(
        s.open_file(&p("missing.bin"), OpenMode::default())
            .await
            .map(|_| ()),
        StorageErrorKind::NotFound,
        "open a missing file without create",
    )?;
    let mut file = ok(s.open_file(&p("r.bin"), rw).await, "open_file")?;
    ok(file.write_at(0, b"hello").await, "write_at")?;
    ok(file.write_at(10, b"x").await, "write_at past the end")?;
    ensure!(
        ok(file.read_at(0, 11).await, "read_at")? == b"hello\0\0\0\0\0x",
        "read_at after writes"
    );
    ok(file.set_len(3).await, "set_len")?;
    ensure!(
        ok(file.read_at(0, 10).await, "read_at")? == b"hel",
        "read_at after set_len"
    );
    ok(file.sync().await, "sync")?;
    let closed = ok(file.close().await, "close the handle")?;
    ensure!(closed.size == 3, "the handle's stat");
    ensure!(
        get(&*s, "r.bin").await? == b"hel",
        "read after random writes"
    );
    let mut read_only = ok(
        s.open_file(&p("r.bin"), OpenMode::default()).await,
        "open read-only",
    )?;
    ensure!(
        read_only.write_at(0, b"x").await.is_err(),
        "a read-only handle wrote"
    );
    Ok(())
}

// ---- Fixtures ----

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`MemoryStorage`] fixture. `reopen` keeps the tree; `outside` is its outside handle.
pub struct MemoryFixture {
    storage: Mutex<Arc<MemoryStorage>>,
}

impl MemoryFixture {
    /// A fresh tree with `options`.
    #[must_use]
    pub fn new(env: Arc<dyn Env>, options: MemoryOptions) -> Self {
        Self {
            storage: Mutex::new(Arc::new(MemoryStorage::new(env, options))),
        }
    }

    /// A fresh tree with another backend's flags.
    #[must_use]
    pub fn like(env: Arc<dyn Env>, caps: StorageCaps) -> Self {
        Self {
            storage: Mutex::new(Arc::new(MemoryStorage::like(env, caps))),
        }
    }
}

impl Fixture for MemoryFixture {
    fn storage(&self) -> Arc<dyn Storage> {
        lock(&self.storage).clone()
    }

    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>> {
        Box::pin(async move {
            let current = lock(&self.storage).clone();
            let _ = current.close().await;
            let fresh = Arc::new(current.reopen());
            *lock(&self.storage) = Arc::clone(&fresh);
            Some(fresh as Arc<dyn Storage>)
        })
    }

    fn outside(&self) -> Option<Arc<dyn Storage>> {
        Some(Arc::new(lock(&self.storage).outside()))
    }
}

/// A [`SqliteVault`](super::SqliteVault) in memory. It cannot be reopened.
pub struct SqliteMemoryFixture {
    vault: super::SqliteVault,
}

impl SqliteMemoryFixture {
    /// A fresh database.
    ///
    /// # Panics
    ///
    /// When SQLite cannot open an in-memory database.
    #[must_use]
    pub fn new(env: Arc<dyn Env>) -> Self {
        Self {
            vault: super::SqliteVault::memory(env).expect("an in-memory SQLite database"),
        }
    }

    /// The vault under test.
    #[must_use]
    pub fn vault(&self) -> super::SqliteVault {
        self.vault.clone()
    }
}

impl Fixture for SqliteMemoryFixture {
    fn storage(&self) -> Arc<dyn Storage> {
        Arc::new(self.vault.files.clone())
    }

    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>> {
        Box::pin(async { None })
    }

    fn outside(&self) -> Option<Arc<dyn Storage>> {
        None
    }
}

/// A [`SqliteVault`](super::SqliteVault) in a file in a temporary folder, natively.
#[cfg(not(target_family = "wasm"))]
pub struct SqliteFileFixture {
    dir: std::path::PathBuf,
    env: Arc<dyn Env>,
    vault: Mutex<super::SqliteVault>,
}

#[cfg(not(target_family = "wasm"))]
impl SqliteFileFixture {
    /// A fresh database in a new temporary folder.
    ///
    /// # Panics
    ///
    /// When the folder or the database cannot be created.
    pub async fn new(env: Arc<dyn Env>) -> Self {
        let dir = Self::temp_dir(&*env);
        Self::open(dir, env).await
    }

    /// The vault under test, as opened last.
    #[must_use]
    pub fn vault(&self) -> super::SqliteVault {
        lock(&self.vault).clone()
    }

    /// A database laid out as vaults made before P1-15c were: 4 KB pages and `fs_chunk` a
    /// `WITHOUT ROWID` table. Such a database is opened as it is, not migrated (owner
    /// decision O6 of the Phase 1 gate), so the suite runs on it too.
    ///
    /// # Panics
    ///
    /// When the folder or the database cannot be created.
    pub async fn with_layout_before_p1_15c(env: Arc<dyn Env>) -> Self {
        let dir = Self::temp_dir(&*env);
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        let conn =
            rusqlite::Connection::open(dir.join("vault.sqlite3")).expect("a SQLite file database");
        conn.execute_batch(
            "PRAGMA page_size = 4096;
             PRAGMA auto_vacuum = INCREMENTAL;
             CREATE TABLE fs_entry (
               id        INTEGER PRIMARY KEY AUTOINCREMENT,
               parent    INTEGER REFERENCES fs_entry(id),
               name      TEXT NOT NULL,
               name_key  TEXT NOT NULL,
               kind      INTEGER NOT NULL,
               size      INTEGER NOT NULL DEFAULT 0,
               modified  INTEGER NOT NULL,
               version   INTEGER NOT NULL,
               UNIQUE (parent, name)
             );
             CREATE INDEX fs_entry_key ON fs_entry (parent, name_key);
             CREATE TABLE fs_chunk (
               entry  INTEGER NOT NULL REFERENCES fs_entry(id) ON DELETE CASCADE,
               seq    INTEGER NOT NULL,
               data   BLOB NOT NULL,
               PRIMARY KEY (entry, seq)
             ) WITHOUT ROWID;
             CREATE TABLE fs_meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;
             INSERT INTO fs_entry (id, parent, name, name_key, kind, modified, version)
               VALUES (1, NULL, '', '', 2, 0, 0);
             PRAGMA user_version = 1;",
        )
        .expect("the layout before P1-15c");
        conn.execute(
            "INSERT INTO fs_meta (key, value) VALUES
               ('next_version', 1), ('name_key_unicode', ''), ('vault_id', ?1)",
            [crate::api::VaultId::generate(&*env).to_string()],
        )
        .expect("the layout before P1-15c");
        drop(conn);
        Self::open(dir, env).await
    }

    fn temp_dir(env: &dyn Env) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut salt = [0u8; 8];
        env.fill_random(&mut salt);
        std::env::temp_dir().join(format!(
            "robsidian-conformance-{}-{}-{:016x}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst),
            u64::from_le_bytes(salt),
        ))
    }

    async fn open(dir: std::path::PathBuf, env: Arc<dyn Env>) -> Self {
        let vault = super::SqliteVault::open_file(dir.clone(), Arc::clone(&env))
            .await
            .expect("a SQLite file database");
        Self {
            dir,
            env,
            vault: Mutex::new(vault),
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl Fixture for SqliteFileFixture {
    fn storage(&self) -> Arc<dyn Storage> {
        Arc::new(lock(&self.vault).files.clone())
    }

    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>> {
        Box::pin(async move {
            let current = lock(&self.vault).clone();
            current.close().ok()?;
            let fresh = super::SqliteVault::open_file(self.dir.clone(), Arc::clone(&self.env))
                .await
                .ok()?;
            let files: Arc<dyn Storage> = Arc::new(fresh.files.clone());
            *lock(&self.vault) = fresh;
            Some(files)
        })
    }

    fn outside(&self) -> Option<Arc<dyn Storage>> {
        None
    }

    fn cleanup(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = lock(&self.vault).close();
            let _ = std::fs::remove_dir_all(&self.dir);
        })
    }
}

/// A [`SqliteVault`](super::SqliteVault) in OPFS under a fresh random `VaultId`, in a
/// dedicated worker. Cleanup closes it and removes its OPFS directory.
#[cfg(target_family = "wasm")]
pub struct BrowserFixture {
    vault_id: crate::api::VaultId,
    env: Arc<dyn Env>,
    vault: Mutex<super::SqliteVault>,
}

#[cfg(target_family = "wasm")]
impl BrowserFixture {
    /// Opens a new vault in OPFS.
    ///
    /// # Panics
    ///
    /// When the vault cannot be opened (no OPFS sync access handles here).
    pub async fn new(env: Arc<dyn Env>) -> Self {
        let vault_id = crate::api::VaultId::generate(&*env);
        let vault = super::SqliteVault::open_browser(vault_id, Arc::clone(&env))
            .await
            .unwrap_or_else(|e| panic!("open_browser: {e}"));
        Self {
            vault_id,
            env,
            vault: Mutex::new(vault),
        }
    }

    /// The vault under test, as opened last.
    #[must_use]
    pub fn vault(&self) -> super::SqliteVault {
        lock(&self.vault).clone()
    }
}

#[cfg(target_family = "wasm")]
impl Fixture for BrowserFixture {
    fn storage(&self) -> Arc<dyn Storage> {
        Arc::new(lock(&self.vault).files.clone())
    }

    fn reopen(&self) -> BoxFuture<'_, Option<Arc<dyn Storage>>> {
        Box::pin(async move {
            let current = lock(&self.vault).clone();
            current.close().ok()?;
            let fresh = super::SqliteVault::open_browser(self.vault_id, Arc::clone(&self.env))
                .await
                .ok()?;
            let files: Arc<dyn Storage> = Arc::new(fresh.files.clone());
            *lock(&self.vault) = fresh;
            Some(files)
        })
    }

    fn outside(&self) -> Option<Arc<dyn Storage>> {
        None
    }

    fn cleanup(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let current = lock(&self.vault).clone();
            let _ = current.close();
            if let Err(e) = super::SqliteVault::delete_browser(self.vault_id).await {
                panic!("removing the test vault's OPFS directory: {e}");
            }
        })
    }
}

// ---- Differential test ----

/// A `SplitMix64` generator: the same seed gives the same run on every platform.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % (n as u64)).unwrap_or(0)
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

/// Names that collide by case or normalization on an insensitive backend.
const NAMES: &[&str] = &[
    "a",
    "b",
    "A",
    "n.md",
    "N.md",
    "caf\u{e9}",
    "cafe\u{301}",
    ".h",
];

fn random_path(rng: &mut Rng) -> VaultPath {
    let depth = 1 + rng.below(3);
    let segments: Vec<&str> = (0..depth).map(|_| NAMES[rng.below(NAMES.len())]).collect();
    p(&segments.join("/"))
}

fn random_op(rng: &mut Rng) -> BatchOp {
    match rng.below(10) {
        0..=3 => BatchOp::Write {
            path: random_path(rng),
            data: pattern(
                rng.below(3) * (CHUNK / 2) + rng.below(40),
                u8::try_from(rng.below(250)).unwrap_or(0),
            ),
            when: if rng.chance(30) {
                WriteCondition::CreateNew
            } else {
                WriteCondition::Any
            },
            modified: None,
        },
        4..=5 => BatchOp::CreateDirAll {
            path: random_path(rng),
        },
        7 => BatchOp::RemoveFile {
            path: random_path(rng),
        },
        8 => BatchOp::RemoveDir {
            path: random_path(rng),
            recursive: rng.chance(60),
        },
        _ => BatchOp::Rename {
            from: random_path(rng),
            to: random_path(rng),
            overwrite: rng.chance(50),
        },
    }
}

/// The result of an op, without versions, identities and times.
fn shape<T>(result: &Result<T, StorageError>, f: impl FnOnce(&T) -> String) -> String {
    match result {
        Ok(v) => format!("ok {}", f(v)),
        Err(e) => format!("err {:?}", e.kind),
    }
}

fn stat_shape(st: &FileStat) -> String {
    format!("{:?} {}", st.kind, st.size)
}

async fn apply_one(s: &dyn Storage, op: BatchOp) -> String {
    match op {
        BatchOp::Write {
            path, data, when, ..
        } => shape(&s.write(&path, data, when).await, stat_shape),
        BatchOp::Rename {
            from,
            to,
            overwrite,
        } => shape(&s.rename(&from, &to, overwrite).await, |()| String::new()),
        BatchOp::RemoveFile { path } => shape(&s.remove_file(&path).await, |()| String::new()),
        BatchOp::RemoveDir { path, recursive } => {
            shape(&s.remove_dir(&path, recursive).await, |()| String::new())
        }
        BatchOp::CreateDirAll { path } => shape(&s.create_dir_all(&path).await, |()| String::new()),
    }
}

/// Everything a backend holds, without versions, identities and times.
async fn snapshot(s: &dyn Storage) -> Result<Vec<(String, EntryKind, u64, Vec<u8>)>, String> {
    let mut entries = s
        .list(None, true)
        .await
        .map_err(|e| format!("list: {:?}", e.kind))?;
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let data = if entry.stat.kind == EntryKind::File {
            s.read(&entry.path)
                .await
                .map_err(|e| format!("read: {:?}", e.kind))?
        } else {
            Vec::new()
        };
        out.push((
            entry.path.as_str().to_owned(),
            entry.stat.kind,
            entry.stat.size,
            data,
        ));
    }
    Ok(out)
}

/// Runs `steps` seeded random operations (single calls, batches, stats and reads) on the
/// fixture's backend and on [`MemoryStorage::like`] its flags, and compares every result
/// and, after each step, everything both hold.
///
/// # Errors
///
/// A description naming the seed and the step of the first difference, which replays
/// with the same seed.
pub async fn differential(
    fixture: &dyn Fixture,
    env: Arc<dyn Env>,
    seed: u64,
    steps: usize,
) -> Result<(), String> {
    let backend = fixture.storage();
    let model = MemoryStorage::like(env, backend.caps());
    let mut rng = Rng(seed);
    for step in 0..steps {
        let at = || format!("seed {seed}, step {step}");
        let (got, expected) = match rng.below(12) {
            0..=7 => {
                let op = random_op(&mut rng);
                (
                    apply_one(&*backend, op.clone()).await,
                    apply_one(&model, op).await,
                )
            }
            8 => {
                let ops: Vec<BatchOp> = (0..=rng.below(3)).map(|_| random_op(&mut rng)).collect();
                let describe = |r: Result<Vec<BatchResult>, super::BatchError>| match r {
                    Ok(results) => format!("ok {}", results.len()),
                    Err(e) => format!("err {} {:?}", e.index, e.error.kind),
                };
                (
                    describe(backend.batch(ops.clone()).await),
                    describe(model.batch(ops).await),
                )
            }
            9 => {
                let path = random_path(&mut rng);
                let describe =
                    |r: &Option<FileStat>| r.as_ref().map_or_else(String::new, stat_shape);
                (
                    shape(&backend.stat(&path).await, describe),
                    shape(&model.stat(&path).await, describe),
                )
            }
            10 => {
                let path = random_path(&mut rng);
                let describe = |d: &Vec<u8>| {
                    format!(
                        "{} bytes {:?}",
                        d.len(),
                        d.iter().take(8).collect::<Vec<_>>()
                    )
                };
                (
                    shape(&backend.read(&path).await, describe),
                    shape(&model.read(&path).await, describe),
                )
            }
            _ => {
                let path = random_path(&mut rng);
                let describe = |l: &Vec<DirEntry>| {
                    let mut names: Vec<&str> = l.iter().map(|e| e.path.as_str()).collect();
                    names.sort_unstable();
                    names.join(",")
                };
                (
                    shape(&backend.list(Some(&path), false).await, describe),
                    shape(&model.list(Some(&path), false).await, describe),
                )
            }
        };
        if got != expected {
            return Err(format!("{}: backend {got:?}, model {expected:?}", at()));
        }
        let (a, b) = (snapshot(&*backend).await?, snapshot(&model).await?);
        if a != b {
            let names = |v: &[(String, EntryKind, u64, Vec<u8>)]| {
                v.iter().map(|e| e.0.clone()).collect::<Vec<_>>()
            };
            return Err(format!(
                "{}: contents differ: backend {:?}, model {:?}",
                at(),
                names(&a),
                names(&b)
            ));
        }
    }
    Ok(())
}

/// The storage's hot paths, `rounds` times over (row P5-09h): writes (plain, new, unchanged,
/// streamed, batched), `stat`, reads whole, in a range and in a batch, listings, renames of a
/// file and of a folder, and removals. Not a conformance case: a backend's test watches what
/// its database does while this runs (for SQLite, that no statement is prepared again).
///
/// # Errors
///
/// [`Outcome::Fail`] when an operation fails.
pub async fn hot_paths(s: &dyn Storage, rounds: usize) -> Result<(), Outcome> {
    let big = pattern(CHUNK + 300, 9);
    mkdir(s, "hot/sub").await?;
    for i in 0..rounds {
        let a = format!("hot/sub/a{i}.md");
        let b = format!("hot/b{i}.md");
        let stat_a = put(s, &a, format!("# A {i}").as_bytes()).await?;
        ok(
            s.write(&p(&b), big.clone(), WriteCondition::CreateNew)
                .await,
            "create new",
        )?;
        ok(
            s.write(
                &p(&a),
                b"# A again".to_vec(),
                WriteCondition::Unchanged(stat_a),
            )
            .await,
            "write unchanged",
        )?;
        let streamed = p(&format!("hot/w{i}.bin"));
        let mut writer = ok(
            s.create_writer(&streamed, WriteCondition::Any, None).await,
            "create_writer",
        )?;
        ok(writer.write(&big[..CHUNK]).await, "writer chunk")?;
        ok(writer.write(&big[CHUNK..]).await, "writer chunk")?;
        ok(writer.commit().await, "writer commit")?;
        ensure!(stat(s, &a).await?.is_some(), "stat {a}");
        ensure!(get(s, &a).await? == b"# A again", "read {a}");
        ok(
            s.read_range(&p(&b), CHUNK as u64 - 5, 10).await,
            "read_range",
        )?;
        let reads = [(p(&a), 0, 4), (p(&b), 7, 100), (p("hot/gone.md"), 0, 4)];
        let (_, results) = s.read_ranges(&reads).await;
        ensure!(results.len() == 3, "read_ranges");
        ok(s.list(Some(&p("hot")), false).await, "list")?;
        ok(s.list(None, true).await, "list everything")?;
        ok(
            s.rename(&p(&a), &p(&format!("hot/c{i}.md")), false).await,
            "rename",
        )?;
        let batch = vec![
            BatchOp::CreateDirAll {
                path: p(&format!("hot/d{i}")),
            },
            BatchOp::Write {
                path: p(&format!("hot/d{i}/e.md")),
                data: b"e".to_vec(),
                when: WriteCondition::Any,
                modified: None,
            },
            BatchOp::RemoveFile {
                path: p(&format!("hot/c{i}.md")),
            },
        ];
        ok(s.batch(batch).await.map_err(|e| e.error), "batch")?;
        ok(s.remove_file(&p(&b)).await, "remove_file")?;
    }
    ok(
        s.rename(&p("hot/sub"), &p("hot/moved"), false).await,
        "rename a folder",
    )?;
    ok(s.remove_dir(&p("hot"), true).await, "remove_dir")?;
    Ok(())
}

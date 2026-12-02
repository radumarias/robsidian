//! Exports the boundary types to TypeScript and checks the set against
//! `docs/design/core-api-types.txt`. Run with `cargo test -p robsidian-core --features ts`.
//!
//! P0-05a chooses where in the web app the files go; until then they are written to a
//! scratch directory under `target/`.

#![cfg(feature = "ts")]

use std::collections::BTreeSet;
use std::path::Path;

use robsidian_core::api::{
    ClientId, CoreError, DeleteMode, DirListing, DocEvent, DocSnapshot, Epoch, ErrorCode,
    ErrorKind, Event, FileEntry, FileId, FileKind, LineageId, Origin, RenameOptions, RequestId,
    SessionId, StorageCaps, StorageSpec, SubscriptionId, Timestamp, VaultId, VaultInfo,
    VaultOptions, VaultPath, VaultState,
};
use ts_rs::{Config, TS};

const LIST: &str = include_str!("../../../docs/design/core-api-types.txt");

fn listed() -> BTreeSet<String> {
    LIST.lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn export_roots(cfg: &Config) {
    macro_rules! export {
        ($($t:ty),* $(,)?) => {
            $(<$t as TS>::export_all(cfg).expect(stringify!($t));)*
        };
    }
    export!(
        ClientId,
        Epoch,
        FileId,
        LineageId,
        RequestId,
        SessionId,
        SubscriptionId,
        Timestamp,
        VaultId,
        VaultPath,
        DeleteMode,
        DirListing,
        FileEntry,
        FileKind,
        RenameOptions,
        StorageCaps,
        StorageSpec,
        VaultInfo,
        VaultOptions,
        VaultState,
        DocEvent,
        DocSnapshot,
        Origin,
        Event,
        CoreError,
        ErrorCode,
        ErrorKind,
    );
}

fn exported(dir: &Path) -> BTreeSet<String> {
    std::fs::read_dir(dir)
        .expect("read export dir")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "ts"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn exported_types_match_the_list() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("robsidian-core-ts");
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = Config::new().with_out_dir(&dir);
    export_roots(&cfg);

    let exported = exported(&dir);
    let listed = listed();
    let missing: Vec<_> = listed.difference(&exported).collect();
    let unlisted: Vec<_> = exported.difference(&listed).collect();
    assert!(
        missing.is_empty() && unlisted.is_empty(),
        "exported TypeScript differs from docs/design/core-api-types.txt\n\
         listed but not exported: {missing:?}\nexported but not listed: {unlisted:?}"
    );
}

#[test]
fn shapes_follow_the_note() {
    let cfg = Config::new();
    let decl = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");

    assert!(decl(FileId::decl(&cfg)).contains("type FileId = string;"));
    assert!(decl(Timestamp::decl(&cfg)).contains("type Timestamp = number;"));
    assert!(decl(Origin::decl(&cfg)).contains(r#"{ "type": "local" }"#));
    let snapshot = decl(DocSnapshot::decl(&cfg));
    assert!(snapshot.contains("update: Uint8Array"), "{snapshot}");
    assert!(snapshot.contains("stateVector: Uint8Array"), "{snapshot}");
    let entry = decl(FileEntry::decl(&cfg));
    assert!(entry.contains("size: number"), "{entry}");
    let error = decl(CoreError::decl(&cfg));
    assert!(error.contains(r#""kind": "notFound""#), "{error}");
    assert!(error.contains("fileId: FileId | null"), "{error}");
    let caps = decl(StorageCaps::decl(&cfg));
    assert!(caps.contains("caseSensitive: boolean"), "{caps}");
    assert!(caps.contains("maxPathBytes: number"), "{caps}");
}

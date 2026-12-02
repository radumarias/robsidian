//! P0-S1 spike: rusqlite over sqlite-wasm-rs with the OPFS `sahpool` VFS, run in a
//! dedicated Web Worker. Throwaway code: it exists to be measured, not reused.

use std::cell::RefCell;

use rusqlite::{Connection, OpenFlags, params};
use sqlite_wasm_rs::WasmOsCallback;
use sqlite_wasm_vfs::sahpool::{OpfsSAHPoolCfgBuilder, OpfsSAHPoolUtil, install};
use wasm_bindgen::prelude::*;

const VFS: &str = "robsidian-sahpool";
const DB: &str = "/vault.db";

thread_local! {
    static POOL: RefCell<Option<OpfsSAHPoolUtil>> = const { RefCell::new(None) };
    static CONN: RefCell<Option<Connection>> = const { RefCell::new(None) };
}

fn now() -> f64 {
    js_sys::global()
        .unchecked_into::<web_sys_perf::WorkerGlobal>()
        .performance()
        .now()
}

mod web_sys_perf {
    use wasm_bindgen::prelude::*;
    #[wasm_bindgen]
    extern "C" {
        pub type WorkerGlobal;
        pub type Performance;
        #[wasm_bindgen(method, getter)]
        pub fn performance(this: &WorkerGlobal) -> Performance;
        #[wasm_bindgen(method)]
        pub fn now(this: &Performance) -> f64;
    }
}

fn err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

fn with_conn<T>(f: impl FnOnce(&Connection) -> Result<T, JsValue>) -> Result<T, JsValue> {
    CONN.with(|c| match c.borrow().as_ref() {
        Some(conn) => f(conn),
        None => Err(JsValue::from_str("database is not open")),
    })
}

/// Installs the sahpool VFS (this grabs an exclusive sync access handle on every
/// pool file) and opens the database. Returns `[install_ms, open_ms]`.
#[wasm_bindgen]
pub async fn open() -> Result<Vec<f64>, JsValue> {
    console_error_panic_hook::set_once();
    let t0 = now();
    let existing = POOL.with(|p| p.borrow().clone());
    let pool = if let Some(pool) = existing {
        if pool.is_paused() {
            pool.resume().await.map_err(err)?;
        }
        pool
    } else {
        let cfg = OpfsSAHPoolCfgBuilder::new()
            .vfs_name(VFS)
            .directory("robsidian/sahpool")
            .initial_capacity(6)
            .build();
        install::<WasmOsCallback>(&cfg, false).await.map_err(err)?
    };
    POOL.with(|p| *p.borrow_mut() = Some(pool));
    let t1 = now();
    let conn = Connection::open_with_flags_and_vfs(
        DB,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        VFS,
    )
    .map_err(err)?;
    conn.execute_batch(
        "PRAGMA synchronous = FULL;
         CREATE TABLE IF NOT EXISTS notes(
             id INTEGER PRIMARY KEY, path TEXT NOT NULL, batch INTEGER NOT NULL, body TEXT NOT NULL);
         CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(path, body);",
    )
    .map_err(err)?;
    // Force the schema and first page to be read, so open time includes real I/O.
    let _: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
        .map_err(err)?;
    let t2 = now();
    CONN.with(|c| *c.borrow_mut() = Some(conn));
    Ok(vec![t1 - t0, t2 - t1])
}

/// Closes the connection and pauses the pool, which releases every OPFS sync
/// access handle so that another tab's worker can open the database.
#[wasm_bindgen]
pub fn close() -> Result<(), JsValue> {
    CONN.with(|c| c.borrow_mut().take());
    POOL.with(|p| match p.borrow().as_ref() {
        Some(pool) if !pool.is_paused() => pool.pause().map_err(err),
        _ => Ok(()),
    })
}

const WORDS: &[&str] = &[
    "vault", "note", "link", "graph", "tag", "daily", "project", "meeting", "idea", "draft",
    "rust", "wasm", "sqlite", "search", "index", "sync", "crdt", "yjs", "editor", "markdown",
    "kanban", "task", "done", "todo", "review", "agent", "model", "local", "device", "key",
    "cipher", "relay", "server", "client", "browser", "worker", "storage", "file", "folder",
    "heading", "list", "quote", "table", "image", "canvas", "mindmap", "audio", "pdf", "clip",
    "the", "a", "of", "and", "to", "in", "is", "for", "on", "with", "as", "at", "by", "from",
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "theta", "lambda", "sigma", "omega",
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn body(rng: &mut Rng, words: usize) -> String {
    let mut s = String::with_capacity(words * 7);
    for i in 0..words {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(WORDS[(rng.next() % WORDS.len() as u64) as usize]);
    }
    s
}

/// Inserts `n` notes (row in `notes` plus row in the FTS5 table) in transactions
/// of `batch` rows, each body `words` words long. Returns elapsed ms.
#[wasm_bindgen]
pub fn insert(n: u32, batch: u32, words: u32) -> Result<f64, JsValue> {
    with_conn(|conn| {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ u64::from(n));
        let t0 = now();
        let mut left = n;
        let mut batch_no: i64 = conn
            .query_row("SELECT coalesce(max(batch), 0) + 1 FROM notes", [], |r| r.get(0))
            .map_err(err)?;
        while left > 0 {
            let k = left.min(batch);
            let tx = conn.unchecked_transaction().map_err(err)?;
            {
                let mut a = tx
                    .prepare_cached("INSERT INTO notes(path, batch, body) VALUES (?1, ?2, ?3)")
                    .map_err(err)?;
                let mut b = tx
                    .prepare_cached("INSERT INTO notes_fts(rowid, path, body) VALUES (?1, ?2, ?3)")
                    .map_err(err)?;
                for i in 0..k {
                    let path = format!("notes/{batch_no}-{i}.md");
                    let text = body(&mut rng, words as usize);
                    a.execute(params![path, batch_no, text]).map_err(err)?;
                    let id = tx.last_insert_rowid();
                    b.execute(params![id, path, text]).map_err(err)?;
                }
            }
            tx.commit().map_err(err)?;
            left -= k;
            batch_no += 1;
        }
        Ok(now() - t0)
    })
}

/// Opens a transaction, inserts `n` rows and returns without committing, so the
/// test can kill the browser while a transaction is open and pages are dirty.
#[wasm_bindgen]
pub fn begin_and_hold(n: u32, words: u32) -> Result<(), JsValue> {
    with_conn(|conn| {
        conn.execute_batch("PRAGMA cache_size = 16; BEGIN IMMEDIATE")
            .map_err(err)?;
        let mut rng = Rng(42);
        let mut a = conn
            .prepare_cached("INSERT INTO notes(path, batch, body) VALUES (?1, -1, ?2)")
            .map_err(err)?;
        for i in 0..n {
            a.execute(params![format!("uncommitted/{i}.md"), body(&mut rng, words as usize)])
                .map_err(err)?;
        }
        Ok(())
    })
}

/// Returns `[notes, fts rows, batches, batches whose size is not batch_size, uncommitted rows]`.
#[wasm_bindgen]
pub fn stats(batch_size: u32) -> Result<Vec<f64>, JsValue> {
    with_conn(|conn| {
        let q = |sql: &str| -> Result<f64, JsValue> {
            conn.query_row(sql, [], |r| r.get::<_, i64>(0))
                .map(|v| v as f64)
                .map_err(err)
        };
        Ok(vec![
            q("SELECT count(*) FROM notes")?,
            q("SELECT count(*) FROM notes_fts")?,
            q("SELECT count(DISTINCT batch) FROM notes WHERE batch > 0")?,
            q(&format!(
                "SELECT count(*) FROM (SELECT batch FROM notes WHERE batch > 0 \
                 GROUP BY batch HAVING count(*) <> {batch_size})"
            ))?,
            q("SELECT count(*) FROM notes WHERE batch = -1")?,
        ])
    })
}

/// Runs an FTS5 MATCH query; returns `[hits, ms]`.
#[wasm_bindgen]
pub fn search(q: &str) -> Result<Vec<f64>, JsValue> {
    with_conn(|conn| {
        let t0 = now();
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM notes_fts WHERE notes_fts MATCH ?1",
                [q],
                |r| r.get(0),
            )
            .map_err(err)?;
        Ok(vec![n as f64, now() - t0])
    })
}

/// `PRAGMA integrity_check` plus the FTS5 integrity check.
#[wasm_bindgen]
pub fn integrity() -> Result<String, JsValue> {
    with_conn(|conn| {
        let ic: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(err)?;
        conn.execute(
            "INSERT INTO notes_fts(notes_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )
        .map_err(err)?;
        Ok(ic)
    })
}

/// Database file size in bytes (`page_count * page_size`) and journal mode.
#[wasm_bindgen]
pub fn info() -> Result<String, JsValue> {
    with_conn(|conn| {
        let pages: i64 = conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(err)?;
        let size: i64 = conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .map_err(err)?;
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .map_err(err)?;
        let version: String = conn
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .map_err(err)?;
        Ok(format!(
            "{{\"bytes\":{},\"journal_mode\":\"{mode}\",\"sqlite\":\"{version}\"}}",
            pages * size
        ))
    })
}

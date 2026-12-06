//! What every SQLite connection of the core is opened with (row P5-09h): the index's in
//! memory, and the storage's (the one connection in memory and in OPFS, the writer and the
//! reader of a file natively).

use rusqlite::Connection;
use rusqlite::config::DbConfig;

/// Sets up a connection the core has just opened, before it prepares any statement.
///
/// It turns on SQLite's query planner stability guarantee (QPSG). Without it, SQLite marks a
/// statement whose plan looked at a bound value (`LIMIT ?`, `LIKE ?`, an `ORDER BY` with
/// `column = ?`, and others) to be prepared again whenever that value changes, and whenever
/// its bindings are cleared, whatever the new value. rusqlite clears the bindings of every
/// statement it returns to its cache (`prepare_cached`), so such a statement was prepared
/// again on every run: in P5-09g, 5,251 times in 5,252 runs of an export's read, 117 of the
/// core worker's 176 ms.
///
/// With the QPSG a plan never depends on a bound value. What that costs the core's
/// statements (docs/design/performance.md, "Statements prepared once (P5-09h)"): a `LIKE ?`
/// cannot use an index on its pattern's prefix (the core's one `LIKE ?`, on `fts_cjk`, has a
/// leading `%` and never could); a `LIMIT ?` is read at run time instead of being coded as a
/// constant; the planner no longer guesses that `column = ?` bound to 0 or 1 is less
/// selective; and natively, STAT4 samples are not used for bound values (the core never runs
/// `ANALYZE`, so it has none, and the Wasm build has no STAT4).
pub(crate) fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    Ok(())
}

#[cfg(any(test, feature = "test-util"))]
pub use log::{StatementLog, StatementRuns};

#[cfg(any(test, feature = "test-util"))]
mod log {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use rusqlite::{Connection, StatementStatus};

    /// How often one statement ran, and how often SQLite prepared it again
    /// (`sqlite3_stmt_status(SQLITE_STMTSTATUS_REPREPARE)`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct StatementRuns {
        /// Runs: each one ends with `sqlite3_reset` or the last row.
        pub runs: u64,
        /// Re-prepares by the end of its first run seen.
        pub first_run: u32,
        /// Re-prepares by the end of its last run.
        pub reprepares: u32,
    }

    /// Every statement run on the connections it watches, by its SQL text, with its
    /// `sqlite3_stmt_status` counters (feature `test-util`, row P5-09h). It reads them through
    /// SQLite's profile trace, at the end of each run.
    #[derive(Clone, Debug, Default)]
    pub struct StatementLog {
        seen: Arc<Mutex<BTreeMap<String, StatementRuns>>>,
    }

    impl StatementLog {
        /// Watches `conn` from now on (it replaces any trace callback the connection had).
        pub(crate) fn attach(&self, conn: &mut Connection) -> rusqlite::Result<()> {
            let seen = Arc::clone(&self.seen);
            conn.trace_v2(
                TraceEventCodes::SQLITE_TRACE_PROFILE,
                Some(move |event: TraceEvent<'_>| {
                    if let TraceEvent::Profile(statement, _) = event {
                        let reprepares = statement.get_status(StatementStatus::RePrepare);
                        let reprepares = u32::try_from(reprepares).unwrap_or(0);
                        let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                        let entry = seen.entry(statement.sql().into_owned()).or_default();
                        if entry.runs == 0 {
                            entry.first_run = reprepares;
                        }
                        entry.runs += 1;
                        // A statement prepared anew (evicted from the cache) starts again at 0.
                        entry.reprepares = entry.reprepares.max(reprepares);
                    }
                }),
            )
        }

        /// Every statement seen, by its SQL text.
        #[must_use]
        pub fn statements(&self) -> Vec<(String, StatementRuns)> {
            let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            seen.iter()
                .map(|(sql, runs)| (sql.clone(), *runs))
                .collect()
        }

        /// The statements SQLite prepared again after their first run.
        #[must_use]
        pub fn reprepared(&self) -> Vec<(String, StatementRuns)> {
            let mut out = self.statements();
            out.retain(|(_, runs)| runs.reprepares > runs.first_run);
            out
        }

        /// The runs of every statement seen.
        #[must_use]
        pub fn runs(&self) -> u64 {
            self.statements().iter().map(|(_, runs)| runs.runs).sum()
        }

        /// The runs of the statements that ran more than once: the ones a re-prepare would
        /// show on.
        #[must_use]
        pub fn repeated_runs(&self) -> u64 {
            self.statements()
                .iter()
                .filter(|(_, runs)| runs.runs > 1)
                .map(|(_, runs)| runs.runs)
                .sum()
        }
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use rusqlite::Connection;

    use super::*;

    /// The cause, as found in P5-09g: a cached statement whose plan looked at a bound value
    /// is prepared again after each run, because rusqlite clears its bindings; with
    /// `configure`, never. Also shows that the log sees a re-prepare.
    #[test]
    fn cached_statements_are_prepared_again_without_the_qpsg_only() {
        const SHAPES: [&str; 3] = [
            "SELECT id FROM e WHERE parent = ?1 ORDER BY name",
            "SELECT id FROM e WHERE parent = ?1 LIMIT ?2",
            "SELECT id FROM e WHERE name LIKE ?1",
        ];
        for qpsg in [false, true] {
            let mut conn = Connection::open_in_memory().unwrap();
            if qpsg {
                configure(&conn).unwrap();
            }
            conn.execute_batch(
                "CREATE TABLE e (id INTEGER PRIMARY KEY, parent INTEGER, name TEXT);
                 CREATE INDEX e_parent ON e (parent, name);
                 INSERT INTO e (parent, name) VALUES (1, 'a'), (1, 'b'), (2, 'c');",
            )
            .unwrap();
            let log = StatementLog::default();
            log.attach(&mut conn).unwrap();
            for i in 0..10_i64 {
                for sql in SHAPES {
                    let mut statement = conn.prepare_cached(sql).unwrap();
                    let count = statement.parameter_count();
                    let mut rows = if count == 2 {
                        statement.query(rusqlite::params![i % 3, 1]).unwrap()
                    } else if sql.contains("LIKE") {
                        statement.query([format!("{i}%")]).unwrap()
                    } else {
                        statement.query([i % 3]).unwrap()
                    };
                    while rows.next().unwrap().is_some() {}
                }
            }
            assert_eq!(log.reprepared().len(), if qpsg { 0 } else { 3 });
            for sql in SHAPES {
                let runs = log
                    .statements()
                    .into_iter()
                    .find(|(seen, _)| seen == sql)
                    .map(|(_, runs)| runs)
                    .unwrap();
                assert_eq!(runs.runs, 10, "{sql}");
                // Every run: binding a value marks the statement too, the first time as well.
                let want = if qpsg { 0 } else { 10 };
                assert_eq!(runs.reprepares, want, "QPSG {qpsg}: {sql}");
                assert_eq!(runs.first_run, want / 10, "QPSG {qpsg}: {sql}");
            }
        }
    }
}

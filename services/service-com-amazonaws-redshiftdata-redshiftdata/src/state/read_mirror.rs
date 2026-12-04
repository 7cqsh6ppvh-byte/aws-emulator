// SPDX-License-Identifier: CC0-1.0

//! Running the statements of DIFFERENT connections at the same time.
//!
//! A data warehouse runs the statements of ONE connection one at a time — a
//! session is one connection, and a submission into a busy one is refused — but
//! it runs the statements of different connections concurrently: a submission
//! made outside a busy session reaches a terminal status while that session's
//! statement is still running.
//!
//! The engine behind one database here is one connection, and an execution holds
//! it for as long as its statements take ([`run_on`]), so a second submission
//! cannot be given that same connection while the first is using it. What it CAN
//! be given is the database as it stands COMMITTED: this module keeps one copy
//! of each open database, taken with the engine's own page-level copy — the same
//! copy a transaction's own connection is given ([`super::transactions`]) — and a
//! submission whose statements only READ runs there, now, instead of waiting for
//! a turn it does not need. That is also what such a statement would see on the
//! real service: it reads the database as it was committed when it started, and
//! not the uncommitted work of the statement running beside it.
//!
//! What stays serialized is everything that CHANGES a database: those
//! submissions take their turn on the committed connection, one at a time and in
//! submission order, so a write lands exactly once and two transactions
//! contending for the same row still serialize. The copy is marked STALE while
//! such a submission runs and refreshed from the committed database when it ends,
//! so a read is only ever served from a copy that holds the committed state.
//!
//! Memory: one copy per OPEN database, so the engine memory this adds is bounded
//! by [`MAX_OPEN_DATABASES`] and by the `max_page_count` each copy is opened
//! with, exactly as the databases it mirrors are. The copy is opened on first
//! use, so a database nothing has run a statement against holds none.

use super::*;

/// Wall-clock bound on ONE copy of a database into the mirror. The copy is the
/// engine's own page copy of a single database, whose size the engine bounds by
/// `max_page_count`; this is the clock it is given, so it can never run
/// unbounded on the blocking-pool thread an execution runs on. The same bound a
/// transaction's copy is given, for the same reason.
const COPY_DEADLINE: Duration = MAX_ENGINE_DEADLINE;

/// The copy of ONE database that concurrent READS are served from.
///
/// Held on the state's own entry for that database (`OpenDatabase`), beside the
/// committed handle, so a submission can be given it without taking the engine
/// lock an execution holds.
#[derive(Debug, Default, Clone)]
pub struct ReadMirror(std::sync::Arc<Mutex<Mirrored>>);

/// The copy itself and whether it may be read.
#[derive(Debug, Default)]
struct Mirrored {
    /// The copy, opened the first time one was needed. `None` until then.
    copy: Option<DatabaseHandle>,
    /// Whether the copy holds the database as it stands COMMITTED. False while a
    /// submission that may change the database is running, and until the copy
    /// has been refreshed from it afterwards — a read is never served from a
    /// copy this is false for.
    committed: bool,
}

impl ReadMirror {
    /// The copy a read may be served from: the one holding the committed state
    /// of the database, or `None` when there is no such copy and the submission
    /// has to take its turn on the database itself.
    fn source(&self) -> Option<DatabaseHandle> {
        let mirrored = self.lock();
        if !mirrored.committed {
            return None;
        }
        mirrored.copy.as_ref().map(std::sync::Arc::clone)
    }

    /// Report that a submission which may CHANGE the database is about to run on
    /// it, so the copy no longer holds what the database will have committed.
    fn mark_changing(&self) {
        self.lock().committed = false;
    }

    /// Bring the copy up to the committed state of `database`, if it is not
    /// there already.
    ///
    /// Called by the execution that holds that database's turn, with the
    /// database locked, so nothing can commit to it while the copy is taken. A
    /// copy a concurrent read is running on is left alone — it is still a
    /// consistent committed state, and the next execution refreshes it once the
    /// read has finished with it.
    fn refresh_from(&self, database: &Database) {
        let mut mirrored = self.lock();
        if mirrored.committed {
            return;
        }
        if mirrored.copy.is_none() {
            // Each copy is opened through `Database::open`, so it carries
            // exactly the confinement a live database does.
            match Database::open() {
                Ok(opened) => {
                    mirrored.copy = Some(std::sync::Arc::new(Mutex::new(opened)));
                }
                // No copy, so no read is served from one: the submissions of
                // this database keep taking their turn on it.
                Err(_unavailable) => return,
            }
        }
        let Some(copy) = mirrored.copy.as_ref().map(std::sync::Arc::clone) else {
            return;
        };
        let mut copy = match copy.try_lock() {
            Ok(copy) => copy,
            // A copy whose read panicked is still a copy: the poisoning says
            // nothing about the pages the engine holds, so it is refreshed like
            // any other.
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            // A read is running on it. The copy stays as it is, and the next
            // execution on this database takes it again.
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if copy_database(database, &mut copy).is_ok() {
            drop(copy);
            mirrored.committed = true;
        }
    }

    /// The cell's own lock, which is held only to read or replace the two fields
    /// above — never for a copy or an execution.
    fn lock(&self) -> std::sync::MutexGuard<'_, Mirrored> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Copy `database` over `copy`: its pages with the engine's own page-level copy,
/// and the catalogue the engine has no notion of beside them.
///
/// Everything a READ of the copy answers from travels: the schemas its tables
/// are held under and the principals whose privileges a read is checked against,
/// the external schemas a Spectrum read resolves through, the query and load
/// records its system tables report, the parameters each connection has set, the
/// counts `PG_LAST_COPY_COUNT()` reports, the storage each table declared,
/// which `PG_TABLE_DEF` and `SVV_TABLE_INFO` report, and the owner of each
/// relation, which `PG_TABLES` reports. The transactions open on
/// the committed database do NOT: each runs on a connection of its own holding
/// work nothing else may read, and a submission whose connection has one open
/// runs on that connection and never here.
fn copy_database(
    database: &Database,
    copy: &mut Database,
) -> Result<(), capture::WarehouseUnavailable> {
    capture::copy_connection(
        &database.connection,
        &mut copy.connection,
        Instant::now() + COPY_DEADLINE,
        COPY_DEADLINE,
    )?;
    copy.committed_writes = database.committed_writes;
    copy.schemas = database.schemas.clone();
    copy.principals = database.principals.clone();
    copy.external = database.external.clone();
    copy.system = database.system.clone();
    copy.settings = database.settings.clone();
    copy.load_counts = database.load_counts.clone();
    copy.encodings = database.encodings.clone();
    copy.distribution = database.distribution.clone();
    copy.owners = database.owners.clone();
    Ok(())
}

/// Where one submission runs, and what it is: the answer [`dispatch`] gives the
/// execution carrying it.
#[derive(Debug)]
pub struct Dispatched {
    /// The database to run on: the copy when this submission runs concurrently,
    /// and the committed database otherwise.
    pub handle: DatabaseHandle,
    /// Whether it runs on the copy, so the execution knows it holds no turn on
    /// the committed database and leaves that database's copy alone.
    pub concurrent: bool,
    /// Whether its statements only READ, which is what decides both that and
    /// whether the copy survives this execution.
    pub reads_only: bool,
}

/// Decide where the submission recorded under `id` runs.
///
/// It runs CONCURRENTLY, on the copy, when all four hold:
///
/// * its turn on the database is not free, so another connection's statement is
///   running or queued there — a submission that can have the database itself
///   runs on it, and reads the committed state directly;
/// * its statements only read ([`redshift_sql::reads_only`]), read off the
///   PARSED statements, so a submission this service cannot read as a query is
///   not taken for one;
/// * its own connection has no transaction open, because that transaction's
///   uncommitted work is what its statements must see, and that lives on the
///   connection the committed database holds;
/// * it was given nothing of the connections this service no longer holds to
///   clear away — a temporary relation to drop, a transaction to roll back —
///   because those belong to the COMMITTED database, and only the execution
///   holding that database can carry them out;
/// * the copy holds the committed state of the database.
///
/// A submission that runs concurrently gives up its place in the database's
/// queue, so the submissions behind it are not held by a statement that is no
/// longer waiting for the database.
pub async fn dispatch<Eng: Send + Sync + 'static>(
    engine: &std::sync::Arc<Eng>,
    id: &str,
    statements: Vec<String>,
    scope: &ConnectionScope,
    slot: &mut Option<QueueSlot>,
    committed: DatabaseHandle,
) -> Dispatched {
    let turn_is_free = slot.as_mut().is_none_or(QueueSlot::turn_is_free);
    // Reading the submission's own text is bounded but BLOCKING work, so it runs
    // on the blocking pool — where this submission runs the engine itself — and
    // never on an async worker. A reading that did not run at all says nothing
    // about the statements, so the submission takes its turn on the database, as
    // one that changes it does.
    let reads_only: bool = tokio::task::spawn_blocking(move || {
        !statements.is_empty() && statements.iter().all(|sql| redshift_sql::reads_only(sql))
    })
    .await
    .unwrap_or_default();
    let serialized = Dispatched {
        handle: std::sync::Arc::clone(&committed),
        concurrent: false,
        reads_only,
    };
    if turn_is_free || !reads_only {
        return serialized;
    }
    // The leftovers of a connection this service has let go of are dropped and
    // rolled back on the committed database by the execution it was handed to,
    // so a submission carrying them cannot run anywhere else.
    if !scope.retired().is_empty() || !scope.retired_transactions().is_empty() {
        return serialized;
    }
    let Some(state) = service_state(&**engine) else {
        return serialized;
    };
    let source = {
        let store = state.lock();
        store.concurrent_read_source(id, scope.key())
    };
    match source {
        Some(handle) => {
            // This submission no longer needs the database, but the ones queued
            // BEHIND it still do: its place in the queue is held until the
            // submission ahead of it has finished with the database, so the turn
            // goes to the next submission in submission order and never past the
            // one that is holding it. The wait itself is bounded by what it waits
            // for — the execution ahead of it, which its own bound ends — and by
            // the slot being released when the task carrying that execution is
            // gone.
            if let Some(mut queued) = slot.take() {
                tokio::spawn(async move {
                    queued.wait_for_turn().await;
                });
            }
            Dispatched {
                handle,
                concurrent: true,
                reads_only,
            }
        }
        None => serialized,
    }
}

/// Report that the submission recorded under `id` is about to run on the
/// COMMITTED database, so the copy of it is marked stale when that submission
/// may change it.
///
/// BLOCKING: it takes the state lock, so it runs where the execution it belongs
/// to runs — on the blocking pool.
pub fn entering<Eng: Send + Sync + 'static>(engine: &Eng, id: &str, reads_only: bool) {
    if reads_only {
        return;
    }
    let Some(state) = service_state(engine) else {
        return;
    };
    let mirror = state.lock().read_mirror(id);
    if let Some(mirror) = mirror {
        mirror.mark_changing();
    }
}

/// Bring the copy of the database the submission recorded under `id` ran on back
/// to the committed state, now that its execution has finished with that
/// database.
///
/// Called by that execution, which still holds its turn on the database, so
/// nothing else is running on it: taking its lock here waits for nothing.
///
/// BLOCKING for the same reason [`entering`] is, and because the copy itself is
/// engine work.
pub fn leaving<Eng: Send + Sync + 'static>(engine: &Eng, id: &str, handle: &DatabaseHandle) {
    let Some(state) = service_state(engine) else {
        return;
    };
    let Some(mirror) = state.lock().read_mirror(id) else {
        return;
    };
    if mirror.source().is_some() {
        // Already the committed state: nothing was committed to this database
        // while this submission held it.
        return;
    }
    let database = handle
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    mirror.refresh_from(&database);
}

impl ComAmazonawsRedshiftdataRedshiftdataState {
    /// The copy of its database a submission may be served a concurrent READ
    /// from, or `None` when it has to take its turn on the database itself.
    ///
    /// `connection` is the key of the connection it runs on: one with a
    /// transaction open on this database reads that transaction's own
    /// uncommitted work, which lives on a connection the committed database
    /// holds and in no copy of it.
    fn concurrent_read_source(&self, id: &str, connection: &str) -> Option<DatabaseHandle> {
        let key = self.database_key_of(id)?;
        if self.holds_transaction_on(&key, connection) {
            return None;
        }
        self.databases.get(&key)?.mirror.source()
    }

    /// The copy kept of the database the submission recorded under `id` runs on.
    fn read_mirror(&self, id: &str) -> Option<ReadMirror> {
        let key = self.database_key_of(id)?;
        Some(self.databases.get(&key)?.mirror.clone())
    }

    /// The key of the database that submission runs on.
    fn database_key_of(&self, id: &str) -> Option<String> {
        let statement = self.statements.get(id)?;
        Some(
            statement
                .target
                .database_key(statement.database.as_deref().unwrap_or_default()),
        )
    }
}

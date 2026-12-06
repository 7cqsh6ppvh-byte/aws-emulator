// SPDX-License-Identifier: CC0-1.0

//! RUNNING the statement an admitted telemetry query carries: the rows its projection
//! answers over the telemetry the account holds.
//!
//! `GetTelemetryQueryResults` answers `rows`, "the result rows returned by the query", as a
//! list of maps of column to value. Those rows are what EVALUATING the submitted statement
//! over the telemetry the scan reads produces — not the records the scan matched: a
//! projection that folds its input (an aggregate), one that computes a value without reading
//! a record (a literal, arithmetic over an aggregate), and each branch of a set operation
//! each answer rows of their own, over however many records the input held. So the statement
//! is RUN, by a real SQL engine in this process ([`rusqlite`]/SQLite, the engine every other
//! data plane of this emulator runs a caller's SQL on), rather than approximated by a reader
//! of its parse tree.
//!
//! ## What the statement runs over
//!
//! One database per run, built from the STORE and dropped with the run:
//!
//! * one table per datastore the account's telemetry is held in, holding the records that
//!   datastore holds — and no operation of this API ingests a telemetry record, so those
//!   tables are empty today and a scan reads no record. The rows a run answers come from the
//!   evaluation over that input, which is why an aggregate still answers its one row;
//! * one view per view the reading of the query resolved through, defined by the SQL that
//!   view's definition is, so a query over a view reads whatever that definition names, as it
//!   now stands;
//! * the FIELDS a record of a datastore carries: every telemetry record carries the instant
//!   it was recorded at ([`TELEMETRY_INSTANT_FIELD`]), which is the field a scan's window
//!   bounds, and the datastore is otherwise read schema-on-read — a field the reading names is
//!   a field of the record, carrying no value where no record holds one.
//!
//! The engine is CONFINED before it is handed the statement, the same way every other SQL
//! plane of this emulator confines it: in memory with no file to attach or write, with the
//! engine's own bounds on a value, a statement and the database installed, with a deadline on
//! the run, and behind a default-deny authorizer that admits a READ and the functions
//! `services/common` names as the ones caller SQL may call. The statement reaches the engine
//! as the parse tree it was admitted as, rendered back out, so what runs is what was read —
//! with every form of the query language the engine has no production of its own for named
//! where it does have one ([`omni_syntax`]), so a projection the language writes is RUN rather
//! than reported as a failure, and the one arithmetic fault the engine absorbs into NULL fails
//! the run it faulted in.
//!
//! A run that the engine cannot complete — a reference the reading cannot bind, an engine
//! fault, a bound this module holds one run to — answers the failure rather than an empty
//! success: `QueryStatus` declares `Failed` for a run that did not produce a result, and the
//! caller is told that rather than being handed rows the run never computed.

mod omni_syntax;

use std::collections::{BTreeSet, HashMap};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ::rusqlite::config::DbConfig;
use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use ::rusqlite::limits::Limit;
use ::rusqlite::types::{Value, ValueRef};
use ::rusqlite::{Connection, OpenFlags};
use ::sqlparser::ast::{
    Expr, Ident, ObjectName, ObjectNamePart, Statement, Visit, VisitMut, Visitor, VisitorMut,
};

/// One result row: the value of each column the projection answered, keyed by that column's
/// name, which is what `Row` is (a map of string to string).
///
/// A column whose value is NULL carries no entry: `Row` has no null, so a value the run has
/// none of is reported by its absence rather than as empty text.
pub type Row = HashMap<String, String>;

/// The field every telemetry record carries the instant it was recorded at in, which is the
/// field a scan's window is bound on.
///
/// SOURCE: this store's own refusal of a scan that bounds no window
/// ([`super::time_range_not_bounded_message`]), whose recorded text tells the caller to add
/// `WHERE `@timestamp` BETWEEN <start_ns> AND <end_ns>` — which names both the field and the
/// unit its instants are held in.
pub const TELEMETRY_INSTANT_FIELD: &str = "@timestamp";

/// What tells a run in flight to stop before its own deadline: the caller of [`evaluate`]
/// sets it when it is no longer waiting for the run, and the engine reads it as it works.
///
/// The engine's work BLOCKS — a thread running a statement cannot be cancelled from outside —
/// so this is what releases that thread: the run is abandoned at the next time the engine asks
/// whether it may continue, rather than when the request that asked for it goes away.
pub type RunCancellation = Arc<AtomicBool>;

/// How many runs this process evaluates at once.
///
/// A run is one thread of the blocking pool for as long as it takes, so this is what stops the
/// statements of one caller taking every thread that pool has: it is far below that pool's own
/// budget, leaving it for the rest of the emulator, and the engine's allocation ceiling
/// ([`MAX_ENGINE_HEAP_BYTES`]) is process-wide, so the runs in flight share it rather than each
/// claiming it. A request that finds no place is throttled rather than queued.
const CONCURRENT_RUNS: usize = 64;

/// How many runs are in flight, which is what [`RunPermit`] takes a place in.
static RUNS_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// A place among the runs this process evaluates at once, released when it is dropped.
///
/// Held by whatever runs the statement, so the place is free again when the ENGINE stops —
/// not when the request that asked for the run stops waiting for it.
#[derive(Debug)]
pub struct RunPermit;

impl RunPermit {
    /// Take a place among the runs in flight, or `None` when every place is taken.
    #[must_use]
    pub fn take() -> Option<Self> {
        RUNS_IN_FLIGHT
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
                (held < CONCURRENT_RUNS).then_some(held + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for RunPermit {
    fn drop(&mut self) {
        RUNS_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How many rows one run may answer.
///
/// `GetTelemetryQueryResults` pages what a run produced, so the whole result set is held in
/// the store until the record is dropped; this is the emulator's OWN bound on that, which is
/// what stops one statement filling the process with rows it computed rather than read. It
/// bounds the COUNT; [`MAX_RESULT_BYTES`] bounds what those rows hold, and a run is refused by
/// whichever of the two it reaches first.
const MAX_RESULT_ROWS: usize = 10_000;

/// How many bytes of VALUES one run may answer, for the same reason: a run's rows are bounded
/// by their size as well as by their count, so a few very wide rows cost no more than many
/// narrow ones. With the runs the store retains
/// ([`super::TELEMETRY_QUERY_RETAINED`]), this is also what bounds the rows the store holds
/// in ALL, however many queries one session runs — which is why the budget is spent on what is
/// actually RETAINED ([`retained_bytes`]) rather than on the engine's own size for a value.
const MAX_RESULT_BYTES: usize = 256 * 1024;

/// What one row of the result set costs before any of its values: the map that holds its
/// entries, and the entry of the row vector that holds it.
const RETAINED_ROW_OVERHEAD: usize = 64;

/// ... and what one ENTRY of a row costs before its name and its value: the map entry and the
/// two strings' own headers.
const RETAINED_ENTRY_OVERHEAD: usize = 64;

/// How long one run may spend in the engine, enforced by the engine's own progress handler.
///
/// A query string is caller-written, so the work it asks for is the caller's choice; a run
/// that has not finished inside this is abandoned and reported as the failure it is.
const RUN_DEADLINE: Duration = Duration::from_secs(5);

/// How long a REQUEST waits for a run to come back: the run's own deadline, and a margin for
/// the engine to be handed the statement and to answer after it stops.
///
/// The two bounds are not the same thing. [`RUN_DEADLINE`] is what the engine holds ITSELF to,
/// and this is what the request holds the WAIT to — so a run that somehow outlives its
/// deadline costs the caller an answer rather than an unbounded wait, and the run is told to
/// stop ([`RunCancellation`]).
pub const MAX_RUN_WAIT: Duration = RUN_DEADLINE.saturating_add(Duration::from_secs(5));

/// How often the engine asks whether the run in flight may continue, in engine instructions.
const PROGRESS_HANDLER_OPS: ::std::os::raw::c_int = 1_000;

/// `SQLITE_LIMIT_LENGTH`: the largest single value the engine will produce.
const MAX_VALUE_BYTES: i32 = 1024 * 1024;

/// `SQLITE_LIMIT_SQL_LENGTH`: the largest statement text the engine will accept. The model
/// already bounds `QueryString` at `@length(1..64000)`; this is the engine's own guard.
const MAX_SQL_BYTES: i32 = 1024 * 1024;

/// `SQLITE_LIMIT_COLUMN`: the widest row the engine will produce.
const MAX_COLUMNS: i32 = 1_000;

/// `SQLITE_LIMIT_EXPR_DEPTH`: the depth bound on one expression tree.
const MAX_EXPR_DEPTH: i32 = 100;

/// `SQLITE_LIMIT_COMPOUND_SELECT`: how many terms one set operation may chain.
const MAX_COMPOUND_SELECT: i32 = 50;

/// `PRAGMA max_page_count`, applied to both schemas a run can write (`main` and `temp`): at
/// SQLite's 4 KiB page this is 64 MiB each, so a statement that materialises a huge
/// intermediate runs out of database rather than out of the host's memory.
const MAX_DATABASE_PAGES: i64 = 16_384;

/// `PRAGMA hard_heap_limit`: the ceiling on what the engine may allocate for one run.
const MAX_ENGINE_HEAP_BYTES: i64 = 64 * 1024 * 1024;

/// The reading of an INSTANT a query string names, which this engine's own library has no
/// function of this name for.
///
/// A scan's window is bounded over instants, and the query language a caller writes names the
/// instant a text or a count of seconds since the epoch spells with this function, so a
/// statement calling it is RUN rather than refused as naming a function that does not exist.
const TO_TIMESTAMP: &str = "to_timestamp";

/// The same reading of an instant taken from a count of SECONDS since the epoch, which is how
/// the same language spells that reading when the count's unit is stated.
const TO_TIMESTAMP_SECONDS: &str = "to_timestamp_seconds";

/// ... and from a count of MILLISECONDS since the epoch.
const TO_TIMESTAMP_MILLIS: &str = "to_timestamp_millis";

/// The instant the RUN is happening at, which is what a statement that bounds its window
/// relative to now reads.
const NOW: &str = "now";

/// The functions this module defines on the engine, which the authorizer admits beside the
/// ones `services/common` names and the ones the query language's own forms are named in
/// ([`omni_syntax::ENGINE_FUNCTIONS`]).
///
const DIALECT_FUNCTIONS: &[&str] = &[TO_TIMESTAMP, TO_TIMESTAMP_SECONDS, TO_TIMESTAMP_MILLIS, NOW];

/// How many nanoseconds one second is, which is the unit an instant is carried in below: the
/// unit the window in [`super::time_range_not_bounded_message`] is bound in, so a reading of
/// an instant and the field it is compared against are in one unit.
const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// ... and how many nanoseconds one millisecond is, for the reading whose argument is a count
/// of those.
const NANOS_PER_MILLI: i64 = 1_000_000;

/// Run `statement` over the telemetry `datastores` hold, read through `views`, and answer the
/// rows it projects — or the engine's own account of why the run did not produce them.
///
/// `views` are the views the reading of the statement resolved through, each as the one query
/// its definition is, so the evaluation reads exactly what the admission read. `cancellation`
/// is what stops the run before its own deadline, for a caller that is no longer waiting for
/// it.
pub fn evaluate(
    statement: &Statement,
    datastores: &[&str],
    views: &[(String, Statement)],
    cancellation: &RunCancellation,
) -> Result<Vec<Row>, String> {
    let mut engine = open().map_err(message_of)?;

    // What a name in the statement resolves to, which is what has to be rendered as ONE
    // quoted name: a dotted view name is one view of this account rather than a table in a
    // schema, and a datastore's name may be a word this engine's grammar reserves.
    let mut relations: Vec<String> = datastores
        .iter()
        .map(|named| (*named).to_string())
        .collect();
    relations.extend(views.iter().map(|(named, _)| named.clone()));

    // The fields a record carries: its own instant, plus every field the reading names.
    let mut fields = Fields::new();
    note_field(&mut fields, TELEMETRY_INSTANT_FIELD);
    read_fields(statement, &mut fields);
    for (_, definition) in views {
        read_fields(definition, &mut fields);
    }

    // Each definition is ONE statement, run as one: the schema this run reads is built before
    // the authorizer below closes the engine to everything but a read.
    for datastore in datastores {
        engine
            .execute(&datastore_definition(datastore, &fields), [])
            .map_err(message_of)?;
    }
    for (named, definition) in views {
        engine
            .execute(&view_definition(named, definition, &relations), [])
            .map_err(message_of)?;
    }
    register_dialect_functions(&engine).map_err(message_of)?;
    omni_syntax::register_omni_syntax(&engine).map_err(message_of)?;
    // Default-deny from here on, so the statement itself can only READ what was just built.
    engine.authorizer(Some(authorize)).map_err(message_of)?;

    projected_rows(
        &mut engine,
        &rendered_for_engine(statement, &relations),
        cancellation,
    )
}

/// A fresh in-memory database, confined before it is handed anything a caller wrote.
///
/// The engine is a real SQL engine, so the statements it would otherwise accept include ones
/// that act on the HOST rather than on this database: `ATTACH DATABASE '<path>'` opens an
/// arbitrary host file, `VACUUM INTO '<path>'` writes one, and a `PRAGMA` turns the switches
/// set here back off. Every one of those is closed — the emulator's own `PRAGMA`s first,
/// because the authorizer installed once the schema is built refuses `PRAGMA` from then on.
fn open() -> ::rusqlite::Result<Connection> {
    // Opened WITHOUT `SQLITE_OPEN_URI`: a URI filename is another way a string could name a
    // file, and nothing here needs one. `SQLITE_OPEN_MEMORY` keeps the database off the
    // filesystem entirely.
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_MEMORY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_in_memory_with_flags(flags)?;

    // `temp_store = MEMORY`: a large sort must not spill a file into the host's temp
    // directory. `max_page_count` on BOTH schemas a run can write, and `hard_heap_limit` on
    // the engine's allocator itself.
    connection.execute_batch(&format!(
        "PRAGMA temp_store = MEMORY;
         PRAGMA hard_heap_limit = {MAX_ENGINE_HEAP_BYTES};
         PRAGMA main.max_page_count = {MAX_DATABASE_PAGES};
         PRAGMA temp.max_page_count = {MAX_DATABASE_PAGES};"
    ))?;

    // Extension loading stays off DELIBERATELY: the dependency's `load_extension` feature is
    // not enabled, so neither the C entry point nor its Rust wrapper is reachable from this
    // crate at all, and the authorizer admits no function that is not named as permitted.
    // Defensive mode: no direct writes to the schema or to shadow tables.
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    // The schema is not trusted either: the views in this database are built from definitions
    // a caller wrote, so one of them cannot reach a function the engine marks as anything but
    // a computation over values (which is what the readings registered below are).
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    // A DOUBLE-QUOTED name is an IDENTIFIER, never a string literal, so a statement naming a
    // field the reading did not find fails as the unknown column it is instead of answering
    // the text inside the quotes.
    for quoted_strings in [DbConfig::SQLITE_DBCONFIG_DQS_DML, DbConfig::SQLITE_DBCONFIG_DQS_DDL] {
        connection.set_db_config(quoted_strings, false)?;
    }

    // No database may be attached at all, which closes `ATTACH` even if the authorizer were
    // ever bypassed.
    connection.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_VALUE_BYTES)?;
    connection.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, MAX_SQL_BYTES)?;
    connection.set_limit(Limit::SQLITE_LIMIT_COLUMN, MAX_COLUMNS)?;
    connection.set_limit(Limit::SQLITE_LIMIT_EXPR_DEPTH, MAX_EXPR_DEPTH)?;
    connection.set_limit(Limit::SQLITE_LIMIT_COMPOUND_SELECT, MAX_COMPOUND_SELECT)?;
    Ok(connection)
}

/// What a submitted statement may do, as a default-deny authorizer: READ the telemetry this
/// run's database was built from, and call a function that computes over values.
///
/// Only a query is ever admitted ([`super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::admit_telemetry_query`]),
/// so nothing a statement legitimately does is a write — and an action a future engine
/// version introduces is refused rather than allowed by omission.
fn authorize(context: AuthContext<'_>) -> Authorization {
    match context.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => {
            Authorization::Allow
        }
        AuthAction::Function { function_name, .. } if permitted_function(function_name) => {
            Authorization::Allow
        }
        _ => Authorization::Deny,
    }
}

/// Whether a statement may call `function_name`: the workspace's ONE list of the functions
/// caller SQL may call, plus the readings this module defines on top of it.
fn permitted_function(function_name: &str) -> bool {
    ::service_common::sqlite_confinement::sql_function_is_permitted(function_name)
        || DIALECT_FUNCTIONS
            .iter()
            .chain(omni_syntax::ENGINE_FUNCTIONS)
            .any(|defined| function_name.eq_ignore_ascii_case(defined))
}

/// Define the readings of an instant this engine's own library has none of.
///
/// Each is a pure computation over the values it is given — INNOCUOUS, in the engine's own
/// terms, which is also what lets a stored view's definition call one.
fn register_dialect_functions(connection: &Connection) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    connection.create_scalar_function(TO_TIMESTAMP, 1, flags, |context| {
        instant_of(context, NANOS_PER_SECOND)
    })?;
    connection.create_scalar_function(TO_TIMESTAMP_SECONDS, 1, flags, |context| {
        instant_of(context, NANOS_PER_SECOND)
    })?;
    connection.create_scalar_function(TO_TIMESTAMP_MILLIS, 1, flags, |context| {
        instant_of(context, NANOS_PER_MILLI)
    })?;
    // Not DETERMINISTIC: it reads the clock, so two calls in one statement may differ. Still
    // INNOCUOUS — it reaches nothing but the clock — which is what lets a stored view's
    // definition call it under the untrusted schema this run confines a view's body to.
    connection.create_scalar_function(
        NOW,
        0,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS,
        |_| Ok(Value::Integer(now_nanos())),
    )
}

/// The instant one value names, as the count of nanoseconds since the epoch a telemetry
/// record carries its own instant as ([`TELEMETRY_INSTANT_FIELD`]).
///
/// `unit_nanos` is how many nanoseconds one unit of a NUMBER handed to this reading is, so the
/// same reading serves a count of seconds and a count of milliseconds. Text is read as the
/// date and time it spells; text that spells none is no instant, which fails the run rather
/// than being read as some other instant.
fn instant_of(context: &Context<'_>, unit_nanos: i64) -> ::rusqlite::Result<Value> {
    let named = match context.get_raw(0) {
        ValueRef::Null => return Ok(Value::Null),
        ValueRef::Integer(count) => return Ok(Value::Integer(count.saturating_mul(unit_nanos))),
        #[allow(clippy::cast_possible_truncation)]
        ValueRef::Real(count) => {
            #[allow(clippy::cast_precision_loss)]
            let nanos = count * unit_nanos as f64;
            return Ok(Value::Integer(nanos.trunc() as i64));
        }
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
    };
    // Read by the workspace's one reader of a written date and time, so two planes asked
    // which instant a text names answer the same.
    match ::service_common::sql_dialect_time::epoch_seconds_of(&named) {
        Some(seconds) => Ok(Value::Integer(seconds.saturating_mul(NANOS_PER_SECOND))),
        None => Err(::rusqlite::Error::UserFunctionError(
            format!("{named:?} is not a timestamp").into(),
        )),
    }
}

/// The instant this run is happening at, in nanoseconds since the epoch.
fn now_nanos() -> i64 {
    ::std::time::SystemTime::now()
        .duration_since(::std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_nanos()).unwrap_or(i64::MAX))
}

/// The fields a record of a datastore is read as carrying: the name as the reading wrote it,
/// keyed by that name folded the way this engine folds an identifier.
///
/// Keyed on the FOLDED name because a field is one field however the reading spells it: two
/// spellings of one name are one column of the record, which is also the only way the
/// definition of that record is a table this engine accepts.
type Fields = ::std::collections::BTreeMap<String, String>;

/// Note that a record carries the field `named`, keeping the spelling first read for it.
fn note_field(fields: &mut Fields, named: &str) {
    if named.is_empty() {
        return;
    }
    fields
        .entry(named.to_ascii_lowercase())
        .or_insert_with(|| named.to_string());
}

/// The table one datastore is read as: one column per field a record of it carries.
fn datastore_definition(named: &str, fields: &Fields) -> String {
    let columns: Vec<String> = fields.values().map(|field| quoted(field)).collect();
    // No record is inserted: no operation of this API ingests a telemetry record, so every
    // datastore of this account is empty and a scan of one reads nothing.
    format!("CREATE TABLE {} ({})", quoted(named), columns.join(", "))
}

/// The view one of the account's views is read as: the query its definition is.
fn view_definition(named: &str, definition: &Statement, relations: &[String]) -> String {
    format!(
        "CREATE VIEW {} AS {}",
        quoted(named),
        rendered_for_engine(definition, relations)
    )
}

/// `named` as one quoted identifier, with the quote inside it escaped the way SQL escapes it.
fn quoted(named: &str) -> String {
    format!("\"{}\"", named.replace('"', "\"\""))
}

/// `statement` as the text the engine is handed: the parse tree it was admitted as, with
/// every name the store resolved rendered as the ONE identifier it names, and every form of
/// the query language the engine has no production for named where it has one
/// ([`omni_syntax`]).
fn rendered_for_engine(statement: &Statement, relations: &[String]) -> String {
    let mut rewritten = statement.clone();
    let mut naming = NameWalk { relations };
    let _ = VisitMut::visit(&mut rewritten, &mut naming);
    omni_syntax::as_engine_productions(&mut rewritten);
    rewritten.to_string()
}

/// The rewriting of the names a statement reads from.
struct NameWalk<'a> {
    /// The names the store resolved for this reading — the account's datastores and the views
    /// it holds.
    relations: &'a [String],
}

impl VisitorMut for NameWalk<'_> {
    /// The walk never stops early: every relation of the statement is rewritten.
    type Break = ();

    fn pre_visit_relation(&mut self, relation: &mut ObjectName) -> ControlFlow<Self::Break> {
        let named = super::dotted_name(relation);
        // A name the store did NOT resolve is one the statement defined for itself (a common
        // table expression), which is left exactly as it was written.
        if self.relations.contains(&named) {
            *relation = ObjectName(vec![ObjectNamePart::Identifier(Ident::with_quote(
                '"', named,
            ))]);
        }
        ControlFlow::Continue(())
    }
}

/// Add every field `statement` names to `fields`.
fn read_fields(statement: &Statement, fields: &mut Fields) {
    let mut walk = FieldWalk {
        fields: BTreeSet::new(),
    };
    let _ = Visit::visit(statement, &mut walk);
    for named in &walk.fields {
        note_field(fields, named);
    }
}

/// The fields a statement names, which are the fields of the record it reads.
#[derive(Debug, Default)]
struct FieldWalk {
    /// Every field named, each once.
    fields: BTreeSet<String>,
}

impl Visitor for FieldWalk {
    /// The walk never stops early: every expression of the statement is read.
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        let named = match expr {
            Expr::Identifier(ident) => Some(ident.value.clone()),
            // A qualified name is the field its last part spells; what qualifies it is the
            // relation it is read from.
            Expr::CompoundIdentifier(parts) => parts.last().map(|ident| ident.value.clone()),
            _ => None,
        };
        if let Some(named) = named.filter(|named| !named.is_empty()) {
            self.fields.insert(named);
        }
        ControlFlow::Continue(())
    }
}

/// The rows running `sql` on `engine` projects, or the engine's own account of why it did not
/// run.
fn projected_rows(
    engine: &mut Connection,
    sql: &str,
    cancellation: &RunCancellation,
) -> Result<Vec<Row>, String> {
    // What the run is held to while it works, asked by the engine itself every so many
    // instructions: its own deadline, and whether anything has told it to stop. Both answers
    // abandon the statement in flight, which is what releases the thread it is running on.
    let deadline = Instant::now() + RUN_DEADLINE;
    let stopped = Arc::clone(cancellation);
    engine
        .progress_handler(
            PROGRESS_HANDLER_OPS,
            Some(move || stopped.load(Ordering::SeqCst) || Instant::now() >= deadline),
        )
        .map_err(message_of)?;

    let mut prepared = engine.prepare(sql).map_err(message_of)?;
    // Each column is named as the statement names it: its alias where it carries one, and
    // otherwise the expression as the statement wrote it.
    let columns: Vec<String> = prepared
        .column_names()
        .map(str::to_string)
        .collect();
    let mut answered: Vec<Row> = Vec::new();
    let mut held = 0usize;
    let mut reading = prepared.query([]).map_err(message_of)?;
    while let Some(record) = reading.next().map_err(message_of)? {
        if answered.len() >= MAX_RESULT_ROWS {
            return Err(format!("the result set is larger than {MAX_RESULT_ROWS} rows"));
        }
        let mut row = Row::new();
        held = held.saturating_add(RETAINED_ROW_OVERHEAD);
        for (index, column) in columns.iter().enumerate() {
            let value = record.get_ref(index).map_err(message_of)?;
            // A null carries no entry at all, so it costs nothing to retain — neither its
            // value nor the column name that would have keyed it.
            let Some(text) = rendered(value) else {
                continue;
            };
            // Charged on what is actually RETAINED: the entry, the column name cloned into
            // it, and the value as the text it is held as — which is what a wide value, a
            // long alias and an encoding that grows a value all cost.
            held = held.saturating_add(retained_bytes(column, &text));
            if held > MAX_RESULT_BYTES {
                return Err(format!(
                    "the result set is larger than {MAX_RESULT_BYTES} bytes"
                ));
            }
            row.insert(column.clone(), text);
        }
        answered.push(row);
    }
    Ok(answered)
}

/// One value as the text a `Row` carries, or `None` for SQL NULL — which a map of strings
/// reports by carrying no entry for that column rather than as empty text.
fn rendered(value: ValueRef<'_>) -> Option<String> {
    match value {
        ValueRef::Null => None,
        ValueRef::Integer(integer) => Some(integer.to_string()),
        // `{:?}` keeps the fractional part of a whole double (`1.0`, not `1`), so an
        // approximate value is told from an exact one.
        ValueRef::Real(double) => Some(format!("{double:?}")),
        ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Some(::hex::encode(bytes)),
    }
}

/// What retaining ONE entry of a row costs this process: the map entry itself, the column
/// name cloned into it as that entry's key, and the value as the text the store holds.
///
/// The whole retained cost, rather than the engine's own size for the value: a row is held as
/// a map of String to String, so a long column name costs once PER ROW, and a value whose
/// text is longer than its bytes (a blob, held as the hex it is reported as) costs what the
/// text costs.
fn retained_bytes(column: &str, value: &str) -> usize {
    RETAINED_ENTRY_OVERHEAD
        .saturating_add(column.len())
        .saturating_add(value.len())
}

/// The engine's own account of a failure, as the text a run records.
///
/// Nothing of it reaches a caller — `GetTelemetryQueryResults` reports a failed run as its
/// `status` and carries no message — so this is what the run is logged as.
fn message_of(error: ::rusqlite::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests;

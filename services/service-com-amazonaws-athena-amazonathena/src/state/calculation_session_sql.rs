// SPDX-License-Identifier: CC0-1.0

//! The SQL a calculation's own Spark SESSION runs: the statements its `spark.sql` and
//! `spark.table` submit, planned and run against the account's Data Catalog.
//!
//! A Spark driver does not interpret a statement in the Python client it was submitted from:
//! it resolves the names the statement carries in the session's catalog, reads the data those
//! tables point at and runs the statement over it. An Athena Spark session's catalog is the
//! account's own Data Catalog ([`GLUE_DATA_CATALOG_NAME`]) — the same catalog a query
//! execution of this service resolves its relations in — so the engine the session is given is
//! the one this crate already runs a submitted statement on ([`catalog_sql::execute`]),
//! reached through the seam the Spark runtime registers for a program
//! ([`::service_common::spark_runtime::SessionSql`]).
//!
//! So one statement a cell submits is answered exactly as the same statement submitted through
//! `StartQueryExecution` is: every relation it names is resolved in that catalog, the objects
//! at the relation's location are read out of this emulator's own object store, and the
//! statement is run over them by the in-process SQL engine. What the cell reads back is what
//! that engine answered — the columns and the values, never a value read off the statement's
//! own text — and a statement the catalog or the engine refused is reported as the failure
//! CLASS that refusal is, so the driver raises what a client branches on: a statement whose own
//! text or whose names are wrong apart from a failure of the engine itself.
//!
//! A statement nothing here ran — one carrying no single statement, one past a bound below —
//! is answered by the refusal that says so. It is never answered with an empty result, which
//! would tell the cell its statement ran and found nothing.

use std::time::SystemTime;

use ::service_common::spark_runtime::{
    SessionSql, ANALYSIS_FAILURE_CLASS, ENGINE_FAILURE_CLASS,
};

use super::*;

/// How many bytes of statement text ONE submission may carry.
///
/// CHOSEN, in the units a submitted code block is bounded in: the modelled `CodeBlock` holds
/// at most 68000 characters, and a statement a cell BUILDS is not bound by that, so the bound
/// is stated here — generous beside any statement a cell writes out, and held where no guest
/// code can reach it.
const MAX_STATEMENT_BYTES: usize = 64 * 1024;

/// How many rows of one answer are handed back to the cell, beside the engine's own ceiling on
/// the rows and bytes one answer may hold at all.
///
/// CHOSEN: the rows travel into the interpreter as one document, so what one statement hands a
/// cell is bounded here as well as by the memory ceiling the run itself is given.
const MAX_ROWS_HANDED: usize = 10_000;

/// How many bytes that document may hold, for the same reason.
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// The ENGINE one calculation's session runs its statements on.
///
/// Built per calculation ([`calculation_session_sql`]), carrying the shared engine this
/// service's store, the Data Catalog and the object store all live in, and the id of the
/// calculation whose cell is submitting — which is what an object a statement WRITES is named
/// after, exactly as a query execution's id names the objects its statement wrote.
#[derive(Clone)]
pub struct CalculationSessionSql<Eng> {
    /// The shared engine: this service's own store, and the Data Catalog and object store the
    /// statement's relations are resolved and read out of.
    engine: ::std::sync::Arc<Eng>,
    /// The calculation this engine answers for.
    calculation_execution_id: String,
    /// The Region the calculation's session was started in, which is the Region whose Data
    /// Catalog a catalog statement of a cell writes: the Data Catalog is regional, so what a
    /// cell registers is a record of the catalog the account's Glue endpoint in that Region
    /// reads.
    region: String,
}

/// Written by hand rather than derived: the seam requires it and the shared engine carries
/// none. It names the calculation and nothing of the store behind it.
impl<Eng> ::std::fmt::Debug for CalculationSessionSql<Eng> {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("CalculationSessionSql")
            .field("calculation_execution_id", &self.calculation_execution_id)
            .finish()
    }
}

/// The engine the session of ONE calculation gets: the statements its cell submits, planned
/// and run against the account's Data Catalog out of the same shared engine every other read
/// of this service uses.
#[must_use]
pub fn calculation_session_sql<Eng: Send + Sync + 'static>(
    engine: ::std::sync::Arc<Eng>,
    calculation_execution_id: &str,
    region: &str,
) -> CalculationSessionSql<Eng> {
    CalculationSessionSql {
        engine,
        calculation_execution_id: calculation_execution_id.to_string(),
        region: region.to_string(),
    }
}

impl<Eng: Send + Sync + 'static> SessionSql for CalculationSessionSql<Eng> {
    fn answered(&self, document: &str) -> String {
        let Some(asked) = Submitted::of(document) else {
            // The seam carries a document; one this engine cannot read is no statement, so
            // nothing ran.
            return refused(ENGINE_FAILURE_CLASS, NOT_RUN_MESSAGE);
        };
        match self.answer(&asked.query, &asked.database) {
            Ok(result) => rendered_answer(&result)
                .unwrap_or_else(|| refused(ENGINE_FAILURE_CLASS, NOT_RUN_MESSAGE)),
            Err(Refusal::Statement(message)) => refused(ANALYSIS_FAILURE_CLASS, &message),
            Err(Refusal::Engine(message)) => refused(ENGINE_FAILURE_CLASS, &message),
        }
    }
}

impl<Eng: Send + Sync + 'static> CalculationSessionSql<Eng> {
    /// What the engine answered for ONE statement, with `database` the session's current one.
    ///
    /// The statement is READ by the same grammar a submitted query is read by
    /// ([`catalog_sql::statement::read`]) and RUN by the same engine
    /// ([`catalog_sql::execute`]), so one statement text has one reading and one answer
    /// however it was submitted — through this API or from a cell of a session.
    fn answer(
        &self,
        text: &str,
        database: &str,
    ) -> Result<query_engine::StoredResultSet, Refusal> {
        if text.len() > MAX_STATEMENT_BYTES {
            return Err(Refusal::Engine(NOT_RUN_MESSAGE.to_string()));
        }
        // The catalog a cell's unqualified name resolves in is the account's own Data
        // Catalog, which is the catalog an Athena Spark session is configured with; the
        // database is the session's current one, and the one the catalog itself holds for
        // every account where the cell named none.
        let context = catalog_sql::statement::QueryContext {
            catalog: GLUE_DATA_CATALOG_NAME.to_string(),
            database: if database.is_empty() {
                DEFAULT_QUERY_DATABASE.to_string()
            } else {
                database.to_string()
            },
        };
        let reading = catalog_sql::statement::read(text, &context);
        // `sql` submits ONE statement, which is what a driver plans and runs; text carrying
        // another count — or text the grammar cannot read at all — is no statement this
        // engine was asked for, and is reported as the statement's own failure in the words
        // the grammar states it in.
        match reading.statements {
            Some(1) => {}
            _ => {
                return Err(Refusal::Statement(catalog_sql::grammar::malformed_statement(
                    text,
                )))
            }
        }
        if let Some(message) = reading.declaration_refusal() {
            return Err(Refusal::Statement(message.to_string()));
        }
        let Some(state) = service_state(&*self.engine) else {
            return Err(Refusal::Engine(NOT_RUN_MESSAGE.to_string()));
        };
        // The engine database this statement runs in, opened on first use and shared with
        // every other statement of that catalog and database — so a table a cell defined is
        // there for the next statement, exactly as it is for a query execution.
        let handle = state
            .lock()
            .query_database(&context.catalog, &context.database)
            .map_err(Refusal::Engine)?;
        let completion = catalog_sql::execute(
            &*self.engine,
            &handle,
            text,
            reading,
            &catalog_sql::Submission {
                id: &self.calculation_execution_id,
                context: &context,
                // A cell submits the statement text itself, with nothing bound to a
                // placeholder: `spark.sql` carries no parameter list.
                parameters: &[],
                // What Lake Formation says the caller may read is resolved for a request's own
                // principal, and a cell's statement is made inside a run rather than by a
                // request this service can put that question for: nothing is known about it,
                // so nothing narrows the read (`crate::state::lake_formation`).
                access: &lake_formation::DataLakeAccess::default(),
                now: SystemTime::now(),
                // The Region the session was started in: a catalog statement a cell runs
                // writes the Data Catalog of that Region, the one the account's own Glue
                // endpoint there reads.
                region: &self.region,
                // No workgroup cutoff applies to a cell's own statement: the bound a
                // workgroup sets is on a QUERY it runs
                // (`WorkGroupConfiguration$BytesScannedCutoffPerQuery`).
                scan_cutoff: None,
                // A statement that writes a table and names no location of its own has
                // nowhere of this session's to write it, so it is refused by the resolution
                // that needs one rather than written somewhere chosen here.
                output_location: None,
                // And an object such a statement writes is stored under the destination
                // bucket's own default encryption, as a write that asks for none is.
                encryption: &None,
            },
        );
        match completion.outcome {
            query_engine::Outcome::Succeeded { result, .. } => Ok(result),
            // What the engine or the catalog said about the statement, raised as the class that
            // failure is: a failure of one of Athena's own classes (a name the catalog does
            // not hold among them) and one the engine reported about the SQL are both the
            // statement's own, which is what an analysis failure names; a bound of this
            // emulator is not.
            query_engine::Outcome::Failed { message, cause, .. } => Err(match cause {
                query_engine::FailureCause::Emulator => Refusal::Engine(message),
                _ => Refusal::Statement(message),
            }),
            // A limit in force on the run stopped it, which is this emulator's bound rather
            // than anything the statement did.
            query_engine::Outcome::Aborted { reason, .. } => Err(Refusal::Engine(reason)),
        }
    }
}

/// Why a statement was not answered with rows: the class the driver raises it as.
enum Refusal {
    /// The STATEMENT's own failure — its text, or a name it carries that the catalog does not
    /// hold — which is what a driver raises an analysis failure for.
    Statement(String),
    /// A failure of the ENGINE itself, including a bound this emulator holds a run to.
    Engine(String),
}

/// What a statement NOTHING RAN is reported with, so a cell is told what did not happen
/// rather than handed an empty answer.
const NOT_RUN_MESSAGE: &str =
    "this emulator did not run the statement submitted, so it has no answer for it";

/// One submission of the seam: the statement, and the database an unqualified name in it
/// resolves in.
struct Submitted {
    /// The statement text the cell submitted.
    query: String,
    /// The session's current database.
    database: String,
}

impl Submitted {
    /// The submission `document` carries, or `None` for a document that is no submission.
    fn of(document: &str) -> Option<Self> {
        let held: ::serde_json::Value = ::serde_json::from_str(document).ok()?;
        let query = held.get("query")?.as_str()?.to_string();
        let database = held
            .get("database")
            .and_then(::serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        Some(Self { query, database })
    }
}

/// The answer the engine gave, as the seam carries it — `None` for one past a bound of this
/// emulator, which is an answer no cell is handed part of.
///
/// Every value is carried as the text Athena reports it as, which is what the result set
/// holds; a column the engine declared a type for carries that type, and one it declared none
/// for carries none — its type is then what the values it answered are, as a dataset built
/// from values reads it.
fn rendered_answer(answered: &query_engine::StoredResultSet) -> Option<String> {
    if answered.rows.len() > MAX_ROWS_HANDED {
        return None;
    }
    let columns: Vec<::serde_json::Value> = answered
        .column_info
        .iter()
        .map(|column| {
            ::serde_json::json!({
                "name": column.name,
                "type": spark_type(&column.r#type),
            })
        })
        .collect();
    let rows: Vec<::serde_json::Value> = answered
        .rows
        .iter()
        .map(|row| {
            ::serde_json::Value::Array(
                row.data
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .map(|datum| match &datum.var_char_value {
                        Some(value) => ::serde_json::Value::String(value.clone()),
                        None => ::serde_json::Value::Null,
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let rendered = ::serde_json::json!({ "columns": columns, "rows": rows }).to_string();
    (rendered.len() <= MAX_ANSWER_BYTES).then_some(rendered)
}

/// The Spark type a column holding the Athena type `reported` carries, and `None` for a type
/// this mapping does not name — the dataset then reads the type off the values themselves.
///
/// The Athena type names are the ones a result set's `ColumnInfo$Type` reports
/// (`crate::state::query_engine`), and each is named here by the Spark type of the same
/// values.
fn spark_type(reported: &str) -> Option<&'static str> {
    let base = reported
        .split_once('(')
        .map_or(reported, |(base, _)| base)
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "tinyint" | "smallint" | "integer" | "int" | "bigint" => Some("bigint"),
        "real" | "float" | "double" | "decimal" => Some("double"),
        "char" | "varchar" | "string" => Some("string"),
        "boolean" => Some("boolean"),
        "date" => Some("date"),
        "timestamp" => Some("timestamp"),
        _ => None,
    }
}

/// The refusal the seam carries: the class the driver raises it as, and the message that
/// refusal's own.
fn refused(class: &str, message: &str) -> String {
    ::serde_json::json!({ "error": { "class": class, "message": message } }).to_string()
}

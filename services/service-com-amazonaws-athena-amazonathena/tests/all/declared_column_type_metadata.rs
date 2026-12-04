// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the TYPE a result column reports for a column of STORED DATA: the
//! type the catalog DECLARES for that column, under Athena's own SQL name for it.
//!
//! The rule under test, from `com.amazonaws.athena#ColumnInfo` (`Type`, `Precision`) and from
//! Athena's data-types reference, which pairs each DDL type name with the SQL name a query
//! reports for it: a result column read from a catalog table is typed by the DECLARATION that
//! table's entry carries — each exact-integer width under its own name (`tinyint`,
//! `smallint`, `integer`, `bigint`) — never by the width the engine serving the query computes
//! its values at and never by the values one run happened to read. A cast names a type in the
//! same vocabulary, an aggregate whose result type is its argument's answers the declared type
//! of that argument, and changing the declaration changes the type the SAME stored rows
//! report.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the declared
//! width, the type family, whether the projection names the column or reads it through a
//! wildcard or an alias, whether the type is named by a declaration, by a cast or by an
//! aggregate over a declared column, and the direction a later declaration moves the width in.
//!
//! The table's data is a REAL object in the object store, written over Amazon S3's own wire,
//! and every Athena call goes through the same `MultiServiceRouter` the emulator boots.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_QUEUED, QUERY_STATE_RUNNING, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the tables below keep their data in, and where the queries write results.
const BUCKET: &str = "athena-declared-type-data";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-declared-type-data/results/";

/// The database the tables below are registered in.
const DATABASE: &str = "declared_type_lake";

/// How long a poll waits for a started query to settle. Generous: what is asserted is the
/// state the execution reaches, never how fast the host reached it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// A SigV4 `Authorization` header naming `service` in its credential scope — the routing key
/// the router claims a request by. Nothing is verified: this harness turns request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// Athena, Glue and Amazon S3 mounted on ONE shared engine, the way the router mounts every
/// service: the catalog Glue holds is the catalog Athena resolves against, and the objects S3
/// holds are the data Athena reads.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// One Athena call that must answer 200.
async fn athena_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request =
        crate::harness::athena_request(crate::harness::ACCOUNT_ACCESS_KEY_ID, operation, body);
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// Write one object at `path`, which for a bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: writing {path} must succeed, got {}",
        response.status()
    );
}

/// Run `sql` to completion and answer with its execution id, failing the case unless the
/// statement SUCCEEDED.
///
/// The wait is on the CONDITION — a terminal state — looked at again until it holds, so how
/// fast the host runs never decides the outcome.
async fn ran(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
    let started = athena_ok(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "QueryExecutionContext": { "Database": DATABASE },
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;
    let id = started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {started}"))
        .to_string();
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let found = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let status = found["QueryExecution"]["Status"].clone();
        let state = status["State"].as_str().unwrap_or_default().to_string();
        if state != QUERY_STATE_QUEUED && state != QUERY_STATE_RUNNING {
            assert_eq!(
                state, QUERY_STATE_SUCCEEDED,
                "case {case:?}: the statement {sql:?} must succeed, got {status}"
            );
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the statement {sql:?} never settled, last state {state:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The whole result set of the execution `id`, as the one page it fits in.
async fn result_set(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 1000 }),
    )
    .await;
    body["ResultSet"].clone()
}

/// The `(name, type, precision)` triple each column of a result set reports, in projection
/// order.
fn reported_columns(case: &str, result_set: &Value) -> Vec<(String, String, i64)> {
    result_set["ResultSetMetadata"]["ColumnInfo"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the column metadata must be a present list, got {result_set}")
        })
        .iter()
        .map(|column| {
            (
                column["Name"].as_str().unwrap_or_default().to_string(),
                column["Type"].as_str().unwrap_or_default().to_string(),
                column["Precision"].as_i64().unwrap_or_default(),
            )
        })
        .collect()
}

/// The values the first DATA row of a result set carries: a read of a DML statement's results
/// puts the column labels in front of them, so the values are in the SECOND row. `None` is the
/// SQL NULL, which carries no value at all.
fn first_row(case: &str, result_set: &Value) -> Vec<Option<String>> {
    let rows = result_set["Rows"].as_array().cloned().unwrap_or_default();
    let row = rows
        .get(1)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a data row, got {result_set}"));
    row["Data"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|datum| datum["VarCharValue"].as_str().map(str::to_string))
        .collect()
}

/// The decimal digits each of Athena's own type names carries, as `ColumnInfo$Precision`
/// reports it.
///
/// Source: Athena's data-types reference — the exact-integer widths are `tinyint` (8-bit, so 3
/// decimal digits), `smallint` (16-bit, 5), `integer` (32-bit, 10) and `bigint` (64-bit, 19);
/// a double carries 17 significant digits; the unbounded character type reports its maximum
/// length; and a boolean is no number at all, so it reports none.
const TINYINT_DIGITS: i64 = 3;
/// See [`TINYINT_DIGITS`].
const SMALLINT_DIGITS: i64 = 5;
/// See [`TINYINT_DIGITS`].
const INTEGER_DIGITS: i64 = 10;
/// See [`TINYINT_DIGITS`].
const BIGINT_DIGITS: i64 = 19;
/// See [`TINYINT_DIGITS`].
const DOUBLE_DIGITS: i64 = 17;
/// See [`TINYINT_DIGITS`].
const VARCHAR_LENGTH: i64 = 2_147_483_647;
/// See [`TINYINT_DIGITS`].
const NO_DIGITS: i64 = 0;

/// The table every row of the first suite reads: one column of each exact-integer width beside
/// one of each other family a delimited object holds, so a read of it reports a type for every
/// declaration the rule covers.
const WIDTHS_COLUMNS: &str =
    "(small tinyint, medium smallint, plain int, wide bigint, label string, flag boolean, \
     amount double)";

/// The one record that table's location holds, written as the delimited text its SerDe reads.
const WIDTHS_RECORD: &str = "7,300,70000,5000000000,desk,true,1.5\n";

/// Every column of that table, as a read of all of them reports them.
const EVERY_COLUMN: &[(&str, &str, i64)] = &[
    ("small", "tinyint", TINYINT_DIGITS),
    ("medium", "smallint", SMALLINT_DIGITS),
    ("plain", "integer", INTEGER_DIGITS),
    ("wide", "bigint", BIGINT_DIGITS),
    ("label", "varchar", VARCHAR_LENGTH),
    ("flag", "boolean", NO_DIGITS),
    ("amount", "double", DOUBLE_DIGITS),
];

/// One row of the typing table: what it is about, the statement, and the
/// `(name, type, precision)` every column of its result must report.
struct TypeCase {
    /// What the row is about.
    case: &'static str,
    /// The statement submitted.
    sql: &'static str,
    /// The columns its result must report, in projection order.
    columns: &'static [(&'static str, &'static str, i64)],
}

/// Register the delimited table `table` over its own prefix under [`BUCKET`], declaring
/// `columns`, and write `record` as the data its location holds.
async fn given_delimited_table(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    columns: &str,
    record: &str,
) {
    ran(
        router,
        case,
        &format!(
            "CREATE EXTERNAL TABLE {table} {columns} ROW FORMAT DELIMITED FIELDS TERMINATED \
             BY ',' LOCATION 's3://{BUCKET}/{table}/'"
        ),
    )
    .await;
    s3_put(router, case, &format!("/{BUCKET}/{table}/rows.csv"), record).await;
}

/// A result column read from a catalog table reports the type its entry DECLARES, and a cast
/// or an aggregate over such a column reports the type its own signature names — in the same
/// vocabulary, whichever named it.
#[tokio::test]
async fn a_result_column_reports_the_declared_type_and_not_the_computed_width() {
    let case = "the declared type of every width";
    let router = emulator();
    s3_put(&router, case, &format!("/{BUCKET}"), "").await;
    ran(&router, case, &format!("CREATE DATABASE {DATABASE}")).await;
    given_delimited_table(&router, case, "widths", WIDTHS_COLUMNS, WIDTHS_RECORD).await;

    let cases: Vec<TypeCase> = vec![
        TypeCase {
            case: "every declared column, each named by the projection",
            sql: "SELECT small, medium, plain, wide, label, flag, amount FROM widths",
            columns: EVERY_COLUMN,
        },
        TypeCase {
            // The same columns read through a WILDCARD, which names none of them: the types
            // are the table's own either way.
            case: "every declared column, read through a wildcard",
            sql: "SELECT * FROM widths",
            columns: EVERY_COLUMN,
        },
        TypeCase {
            case: "one narrow column on its own",
            sql: "SELECT small FROM widths",
            columns: &[("small", "tinyint", TINYINT_DIGITS)],
        },
        TypeCase {
            // An ALIAS renames the column and leaves its type alone.
            case: "a narrow column under an alias",
            sql: "SELECT medium AS by_another_name FROM widths",
            columns: &[("by_another_name", "smallint", SMALLINT_DIGITS)],
        },
        TypeCase {
            // A CAST names a type in the same vocabulary a declaration does.
            case: "a cast to each exact-integer width",
            sql: "SELECT CAST(1 AS tinyint) AS a, CAST(1 AS smallint) AS b, \
                  CAST(1 AS int) AS c, CAST(1 AS bigint) AS d",
            columns: &[
                ("a", "tinyint", TINYINT_DIGITS),
                ("b", "smallint", SMALLINT_DIGITS),
                ("c", "integer", INTEGER_DIGITS),
                ("d", "bigint", BIGINT_DIGITS),
            ],
        },
        TypeCase {
            // An aggregate whose result type is its ARGUMENT's answers a value of that
            // column's declared type; a SUM accumulates into the 64-bit type whatever width
            // it adds up.
            case: "aggregates over the narrow columns",
            sql: "SELECT min(small) AS lowest, max(medium) AS highest, sum(small) AS total \
                  FROM widths",
            columns: &[
                ("lowest", "tinyint", TINYINT_DIGITS),
                ("highest", "smallint", SMALLINT_DIGITS),
                ("total", "bigint", BIGINT_DIGITS),
            ],
        },
    ];

    for row in &cases {
        let id = ran(&router, row.case, row.sql).await;
        let result_set = result_set(&router, row.case, &id).await;
        let reported = reported_columns(row.case, &result_set);
        let expected: Vec<(String, String, i64)> = row
            .columns
            .iter()
            .map(|(name, column_type, precision)| {
                ((*name).to_string(), (*column_type).to_string(), *precision)
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {:?}: expected the columns {expected:?}, got {reported:?}",
            row.case
        );
    }

    // The values are the ones the object holds, reported as values of those types: a
    // declaration decides how a value is TYPED, never what it is.
    let id = ran(
        &router,
        case,
        "SELECT small, medium, plain, wide, label, flag, amount FROM widths",
    )
    .await;
    let values = first_row(case, &result_set(&router, case, &id).await);
    let expected: Vec<Option<String>> = ["7", "300", "70000", "5000000000", "desk", "true", "1.5"]
        .iter()
        .map(|value| Some((*value).to_string()))
        .collect();
    assert_eq!(
        values, expected,
        "case {case:?}: expected the stored record {expected:?}, got {values:?}"
    );
}

/// A later DECLARATION decides the type the SAME stored rows report: narrowing the declared
/// width of a column whose stored value still fits it reports the narrowed type, and widening
/// it again reports the wider one — the value being the one the object holds throughout.
#[tokio::test]
async fn a_changed_declaration_changes_the_type_the_same_rows_report() {
    let case = "a changed declaration";
    let router = emulator();
    s3_put(&router, case, &format!("/{BUCKET}"), "").await;
    ran(&router, case, &format!("CREATE DATABASE {DATABASE}")).await;
    given_delimited_table(&router, case, "counts", "(id int, name string)", "7,desk\n").await;

    // One row: what it is about, the declaration to put the column list under — `None` for
    // the read before any change — and the type and precision the column must then report.
    let cases: Vec<(&str, Option<&str>, &str, i64)> = vec![
        (
            "the declaration the table was registered with",
            None,
            "integer",
            INTEGER_DIGITS,
        ),
        (
            "narrowed to a width the stored value still fits",
            Some("ALTER TABLE counts REPLACE COLUMNS (id smallint, name string)"),
            "smallint",
            SMALLINT_DIGITS,
        ),
        (
            "narrowed again, to the narrowest width that holds it",
            Some("ALTER TABLE counts REPLACE COLUMNS (id tinyint, name string)"),
            "tinyint",
            TINYINT_DIGITS,
        ),
        (
            "widened past every width it was declared at before",
            Some("ALTER TABLE counts REPLACE COLUMNS (id bigint, name string)"),
            "bigint",
            BIGINT_DIGITS,
        ),
    ];

    for (row, change, column_type, precision) in cases {
        if let Some(change) = change {
            ran(&router, row, change).await;
        }
        let id = ran(&router, row, "SELECT id, name FROM counts").await;
        let result_set = result_set(&router, row, &id).await;
        let reported = reported_columns(row, &result_set);
        let expected = vec![
            ("id".to_string(), column_type.to_string(), precision),
            ("name".to_string(), "varchar".to_string(), VARCHAR_LENGTH),
        ];
        assert_eq!(
            reported, expected,
            "case {row:?}: expected the columns {expected:?}, got {reported:?}"
        );
        let values = first_row(row, &result_set);
        assert_eq!(
            values,
            vec![Some("7".to_string()), Some("desk".to_string())],
            "case {row:?}: expected the stored row to read unchanged, got {values:?}"
        );
    }
}

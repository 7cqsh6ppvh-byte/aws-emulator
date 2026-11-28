// SPDX-License-Identifier: CC0-1.0

//! The AGGREGATES and the DATE/TIME readings of Athena's own SQL library, over a table the
//! Data Catalog holds.
//!
//! The rules under test:
//!
//! * a statement may call any aggregate of Athena's SQL library — the approximate counts and
//!   percentiles, the conditional and truth-valued folds, and the by-value folds — and the
//!   value it answers is computed over the rows the statement read;
//! * a statement may call that library's date/time readings — the ISO 8601 text of an instant
//!   read as that instant, and an instant rendered by a format — wherever an expression may
//!   stand, so a column of ISO 8601 text can be bucketed and counted;
//! * the type each such column reports is the signature of the call, not the storage class of
//!   the values it happened to produce.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the fold
//! called and the column it folds, the values it is given (including the NULLs an aggregate
//! skips), the instants read, and the directives a format states.
//!
//! The table is created over GLUE's own wire against the same shared engine, its data is
//! written as objects of the object store, and every Athena call goes through the same
//! `MultiServiceRouter` the emulator boots.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the tables below keep their data in.
const BUCKET: &str = "athena-trino-functions";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-trino-functions/results/";

/// The database the tables below are registered in.
const DATABASE: &str = "trino_fn_db";

/// The table the aggregates fold.
const SALES_TABLE: &str = "sales";

/// The event log whose timestamp column holds ISO 8601 text.
const EVENTS_TABLE: &str = "events";

/// The rows of [`SALES_TABLE`], as the delimited text its object holds: a name, an amount and
/// a flag, with one row carrying no amount at all so every fold skips a NULL.
const SALES_ROWS: &str = "desk,10\nlamp,20\nchair,5\ndesk,30\nstool,\n";

/// The rows of [`EVENTS_TABLE`]: an id and the ISO 8601 text of the instant it happened at,
/// spanning two calendar days and written in the forms that text comes in.
const EVENT_ROWS: &str = "1,2024-03-05T06:07:08Z\n2,2024-03-05T23:59:59.500Z\n\
                          3,2024-03-06T00:00:00+02:00\n4,2024-03-06T12:00:00\n";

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
/// service.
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
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonAthena.{operation}"))
        .header("authorization", authorization("athena"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// Write one object at `path`, which for a bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, path: &str, body: &str) {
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
        "setup: writing s3://{path} must succeed, got {}",
        response.status()
    );
}

/// Run `sql` to a terminal state and answer the execution it settled as, with the id it was
/// started under.
async fn run(router: &MultiServiceRouter, case: &str, sql: &str) -> (String, Value) {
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
        .unwrap_or_else(|| panic!("case {case:?}: expected a query execution id, got {started}"))
        .to_string();
    let waited = Instant::now();
    loop {
        let body = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let execution = body["QueryExecution"].clone();
        let state = execution["Status"]["State"].as_str().unwrap_or_default();
        if state == QUERY_STATE_SUCCEEDED || state == QUERY_STATE_FAILED {
            return (id, execution);
        }
        assert!(
            waited.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: the execution never reached a terminal state, last saw {execution}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of a result set, as the text each of its values carries.
type ResultRow = Vec<Option<String>>;

/// What one read answered: the type each of its columns reports, and its data rows.
struct Answer {
    /// One `(name, type)` per column, in projection order.
    columns: Vec<(String, String)>,
    /// The data rows, without the column-label row a read of a DML result set carries.
    rows: Vec<ResultRow>,
}

/// Run `sql`, require it SUCCEEDED, and answer what it reported.
async fn read_of(router: &MultiServiceRouter, case: &str, sql: &str) -> Answer {
    let (id, execution) = run(router, case, sql).await;
    assert_eq!(
        execution["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: {sql} must succeed, got {execution}"
    );
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 100 }),
    )
    .await;
    let columns = body["ResultSet"]["ResultSetMetadata"]["ColumnInfo"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|column| {
            (
                column["Name"].as_str().unwrap_or_default().to_string(),
                column["Type"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let rows = body["ResultSet"]["Rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .skip(1)
        .map(|row| {
            row["Data"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|datum| datum["VarCharValue"].as_str().map(str::to_string))
                .collect()
        })
        .collect();
    Answer { columns, rows }
}

/// Stand the suite's database, objects and tables up.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    s3_put(&router, &format!("/{BUCKET}"), "").await;
    s3_put(
        &router,
        &format!("/{BUCKET}/data/{SALES_TABLE}/rows.csv"),
        SALES_ROWS,
    )
    .await;
    s3_put(
        &router,
        &format!("/{BUCKET}/data/{EVENTS_TABLE}/rows.csv"),
        EVENT_ROWS,
    )
    .await;
    for sql in [
        format!("CREATE DATABASE `{DATABASE}`"),
        format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{SALES_TABLE}` \
             (`name` string, `amount` int, `flag` string) \
             ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE \
             LOCATION 's3://{BUCKET}/data/{SALES_TABLE}/'"
        ),
        format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{EVENTS_TABLE}` (`id` int, `ts` string) \
             ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE \
             LOCATION 's3://{BUCKET}/data/{EVENTS_TABLE}/'"
        ),
    ] {
        let (_, execution) = run(&router, "setup", &sql).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "setup: {sql} must succeed, got {execution}"
        );
    }
    router
}

/// One row of the aggregate table: what the row is, the projected expression, the value it
/// must answer, and the type the column it leaves reports.
type Folded = (&'static str, String, Option<&'static str>, &'static str);

/// RULE: every aggregate of Athena's SQL library folds the rows the statement read, skipping
/// the NULLs an aggregate skips, and the column it leaves reports the type its signature
/// gives it.
///
/// The rows differ along the fold called, the column it folds, whether that column carries a
/// NULL, and — for the percentile — where in the ordering the percentage falls.
#[tokio::test]
async fn every_aggregate_of_athenas_library_folds_the_rows_it_read() {
    let router = seeded().await;
    let from = format!("FROM `{DATABASE}`.`{SALES_TABLE}`");

    // (case, the projected expression, the value it must answer, the type the column reports)
    //
    // The table holds (desk, 10), (lamp, 20), (chair, 5), (desk, 30) and (stool, NULL).
    let rows: Vec<Folded> = vec![
        (
            "the distinct values of a text column",
            "approx_distinct(name)".to_string(),
            Some("4"),
            "bigint",
        ),
        (
            "the distinct values of a column carrying a NULL, which is no input value",
            "approx_distinct(amount)".to_string(),
            Some("4"),
            "bigint",
        ),
        (
            "the median of a numeric column",
            "approx_percentile(amount, 0.5)".to_string(),
            Some("10"),
            "integer",
        ),
        (
            "the least value, at a percentage of zero",
            "approx_percentile(amount, 0.0)".to_string(),
            Some("5"),
            "integer",
        ),
        (
            "the greatest value, at a percentage of one",
            "approx_percentile(amount, 1.0)".to_string(),
            Some("30"),
            "integer",
        ),
        (
            "the rows a predicate holds of",
            "count_if(amount > 8)".to_string(),
            Some("3"),
            "bigint",
        ),
        (
            "the rows no row holds of",
            "count_if(amount > 100)".to_string(),
            Some("0"),
            "bigint",
        ),
        (
            "whether any row holds of a predicate",
            "bool_or(amount > 25)".to_string(),
            Some("true"),
            "boolean",
        ),
        (
            "whether every row holds of one",
            "bool_and(amount > 25)".to_string(),
            Some("false"),
            "boolean",
        ),
        (
            "the same fold under its documented alias",
            "every(amount > 1)".to_string(),
            Some("true"),
            "boolean",
        ),
        (
            "the value at the greatest of another column",
            "max_by(name, amount)".to_string(),
            Some("desk"),
            "varchar",
        ),
        (
            "the value at the least of it",
            "min_by(name, amount)".to_string(),
            Some("chair"),
            "varchar",
        ),
        (
            "a fold over a predicate no row satisfies, whose truth value is none at all",
            "bool_or(amount > 100 AND amount < 0)".to_string(),
            Some("false"),
            "boolean",
        ),
    ];

    for (case, projected, expected, reported) in &rows {
        let answer = read_of(
            &router,
            case,
            &format!("SELECT {projected} AS folded {from}"),
        )
        .await;
        assert_eq!(
            answer.rows,
            vec![vec![expected.map(str::to_string)]],
            "case {case:?}: expected {expected:?} from {projected}, got {:?}",
            answer.rows
        );
        assert_eq!(
            answer.columns,
            vec![("folded".to_string(), (*reported).to_string())],
            "case {case:?}: expected the column to report {reported}, got {:?}",
            answer.columns
        );
    }

    // The folds are computed per GROUP, over the rows of that group alone.
    let grouped = read_of(
        &router,
        "the folds of each group",
        &format!(
            "SELECT name, count_if(amount > 8) AS big, approx_distinct(amount) AS held \
             {from} GROUP BY name ORDER BY name"
        ),
    )
    .await;
    assert_eq!(
        grouped.rows,
        vec![
            vec![
                Some("chair".to_string()),
                Some("0".to_string()),
                Some("1".to_string()),
            ],
            vec![
                Some("desk".to_string()),
                Some("2".to_string()),
                Some("2".to_string()),
            ],
            vec![
                Some("lamp".to_string()),
                Some("1".to_string()),
                Some("1".to_string()),
            ],
            vec![
                Some("stool".to_string()),
                Some("0".to_string()),
                Some("0".to_string()),
            ],
        ],
        "case the folds of each group: got {:?}",
        grouped.rows
    );

    // A percentage that names no fraction of the values is refused rather than answered.
    let (_, refused) = run(
        &router,
        "a percentage outside the published range",
        &format!("SELECT approx_percentile(amount, 1.5) AS folded {from}"),
    )
    .await;
    assert_eq!(
        refused["Status"]["State"].as_str(),
        Some(QUERY_STATE_FAILED),
        "case a percentage outside the range: the statement must fail, got {refused}"
    );
}

/// RULE: the ISO 8601 text of an instant is read as that instant, and an instant is rendered
/// by the directives its format states — so a column of such text can be bucketed by day and
/// counted.
///
/// The rows differ along the format's directives, the parts the ISO 8601 text writes, and
/// whether the reading stands in the select list or under an aggregate.
#[tokio::test]
async fn the_date_time_readings_of_athenas_library_answer_over_the_text_they_are_given() {
    let router = seeded().await;
    let from = format!("FROM `{DATABASE}`.`{EVENTS_TABLE}`");

    // The daily rollup: the instants of the event log, bucketed by calendar day and counted.
    let rollup = read_of(
        &router,
        "a daily rollup of an ISO 8601 event log",
        &format!(
            "SELECT date_format(from_iso8601_timestamp(ts), '%Y-%m-%d') AS day, \
             count(*) AS n {from} GROUP BY 1 ORDER BY 1"
        ),
    )
    .await;
    assert_eq!(
        rollup.rows,
        vec![
            vec![Some("2024-03-05".to_string()), Some("2".to_string())],
            vec![Some("2024-03-06".to_string()), Some("2".to_string())],
        ],
        "case a daily rollup: expected one row per calendar day, got {:?}",
        rollup.rows
    );
    assert_eq!(
        rollup.columns.first().map(|(_, reported)| reported.as_str()),
        Some("varchar"),
        "case a daily rollup: a rendered instant is character data, got {:?}",
        rollup.columns
    );

    // (case, the projected expression, the value the first event's row must carry, the type
    // the column reports)
    let rows: Vec<(&str, &str, &str, &str)> = vec![
        (
            "the instant an ISO 8601 text names",
            "from_iso8601_timestamp(ts)",
            "2024-03-05 06:07:08.000",
            "timestamp",
        ),
        (
            "the calendar day it names",
            "from_iso8601_date(ts)",
            "2024-03-05",
            "date",
        ),
        (
            "the day of that instant, rendered",
            "date_format(from_iso8601_timestamp(ts), '%Y/%m/%d')",
            "2024/03/05",
            "varchar",
        ),
        (
            "its time of day, rendered on the 24-hour clock",
            "date_format(from_iso8601_timestamp(ts), '%T')",
            "06:07:08",
            "varchar",
        ),
        (
            "its time of day on the 12-hour clock",
            "date_format(from_iso8601_timestamp(ts), '%h:%i %p')",
            "06:07 AM",
            "varchar",
        ),
        (
            "the names of its month and weekday",
            "date_format(from_iso8601_timestamp(ts), '%M %W')",
            "March Tuesday",
            "varchar",
        ),
        (
            "a format carrying a literal percent",
            "date_format(from_iso8601_timestamp(ts), '%Y%%')",
            "2024%",
            "varchar",
        ),
    ];

    for (case, projected, expected, reported) in &rows {
        let answer = read_of(
            &router,
            case,
            &format!("SELECT {projected} AS answered {from} WHERE id = 1"),
        )
        .await;
        assert_eq!(
            answer.rows,
            vec![vec![Some((*expected).to_string())]],
            "case {case:?}: expected {expected:?} from {projected}, got {:?}",
            answer.rows
        );
        assert_eq!(
            answer.columns,
            vec![("answered".to_string(), (*reported).to_string())],
            "case {case:?}: expected the column to report {reported}, got {:?}",
            answer.columns
        );
    }

    // Every form the log's text comes in names the instant its own fields state: a
    // fractional second, a zone offset, and no zone at all.
    let every = read_of(
        &router,
        "every form the text comes in",
        &format!(
            "SELECT id, date_format(from_iso8601_timestamp(ts), '%Y-%m-%d %H:%i:%S') AS at \
             {from} ORDER BY id"
        ),
    )
    .await;
    assert_eq!(
        every.rows,
        vec![
            vec![Some("1".to_string()), Some("2024-03-05 06:07:08".to_string())],
            vec![Some("2".to_string()), Some("2024-03-05 23:59:59".to_string())],
            vec![Some("3".to_string()), Some("2024-03-06 00:00:00".to_string())],
            vec![Some("4".to_string()), Some("2024-03-06 12:00:00".to_string())],
        ],
        "case every form the text comes in: got {:?}",
        every.rows
    );

    // A text written in a format, read back by that format, and a count of seconds since
    // the epoch: both name an instant the same renderings then write.
    let others = read_of(
        &router,
        "a text read by its format and a count of seconds",
        &format!(
            "SELECT date_format(date_parse('2024-03-02', '%Y-%m-%d'), '%Y/%m/%d') AS parsed, \
             date_format(from_unixtime(86400), '%Y-%m-%d') AS epoch, \
             from_unixtime(1709337600) AS instant {from} WHERE id = 1"
        ),
    )
    .await;
    assert_eq!(
        others.rows,
        vec![vec![
            Some("2024/03/02".to_string()),
            Some("1970-01-02".to_string()),
            Some("2024-03-02 00:00:00.000".to_string()),
        ]],
        "case a text read by its format and a count of seconds: got {:?}",
        others.rows
    );
    assert_eq!(
        others
            .columns
            .iter()
            .map(|(_, reported)| reported.as_str())
            .collect::<Vec<&str>>(),
        vec!["varchar", "varchar", "timestamp"],
        "case a text read by its format and a count of seconds: got {:?}",
        others.columns
    );

    // A text that names no instant at all is refused rather than answered.
    let (_, refused) = run(
        &router,
        "a text that names no instant",
        &format!("SELECT from_iso8601_timestamp(name) AS answered FROM `{DATABASE}`.`{SALES_TABLE}`"),
    )
    .await;
    assert_eq!(
        refused["Status"]["State"].as_str(),
        Some(QUERY_STATE_FAILED),
        "case a text that names no instant: the statement must fail, got {refused}"
    );
}

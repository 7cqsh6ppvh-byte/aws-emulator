// SPDX-License-Identifier: CC0-1.0

//! What a read of a query execution REPORTS about a run that has reached a terminal state,
//! driven end to end over the same router the emulator boots.
//!
//! TWO RULES, each read back through BOTH places one `GetQueryExecution` reports it: the
//! modelled `QueryExecution` and the flattened `QueryExecutionDetail` projection beside it.
//!
//! * A definition the Hive DDL engine refuses because the TABLE it defines is already in the
//!   data catalog reports, as its `StateChangeReason`, the failed task's own line followed by
//!   the metastore's already-exists EXCEPTION rendering for a table — whose only variable
//!   part is the BARE table name, however the statement spelled that name. The error message
//!   beside it is the service's own sentence for the condition instead, so neither text is
//!   derived from the other, and the condition of an already-held DATABASE — which the task
//!   reports with the bare sentence and no exception rendering at all — is the contrast that
//!   shows the wrapper belongs to the table condition rather than to collisions in general.
//! * The scan counters of a run report the data the plan actually had to READ:
//!   `QueryExecutionStatistics$DataScannedInBytes` is "the number of bytes in the data that
//!   was queried" (Smithy, `QueryExecutionStatistics$DataScannedInBytes`), and the
//!   `QueryExecutionDetail$Stats` projection's `ProcessedBytes`, `ProcessedRows` and
//!   `ProcessedInputRows` are that same measure and the rows it came from. A plan that
//!   reached no data file at all therefore reports zero in all four, however many values the
//!   run computed or rows it answered with, and a plan that did read one reports what that
//!   read cost and how many rows it went through rather than how many it answered.
//!
//! Each suite is a TABLE whose rows differ along what its rule generalises over: the form the
//! statement named the colliding table in (on its own, qualified, double-quoted,
//! backquoted) and the name itself for the first; and WHY a plan reaches no data — a table of
//! an open table format nothing has committed to though an object already sits at its
//! location, a location holding no object at all, a statement naming no relation — beside the
//! contrasting plans that do read a file, projected and aggregated, for the second.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket every table here keeps its objects in, and where the results go.
const BUCKET: &str = "athena-terminal-report";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-terminal-report/results/";

/// The database every table here lives in.
const DATABASE: &str = "terminal_report";

/// How long a poll waits for a started query to settle. Generous: what is asserted is the
/// state the execution reaches, never how fast the host got there.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// What the Hive DDL engine writes in front of what a failed task reported: the task that
/// failed and the return code it failed with, which carries nothing from the request.
const DDL_TASK_FAILED: &str =
    "FAILED: Execution Error, return code 1 from org.apache.hadoop.hive.ql.exec.DDLTask.";

/// The `AthenaError$ErrorCategory` of a failure the submitted statement caused: the
/// documented list is "1 - System, 2 - User, 3 - Other".
const ERROR_CATEGORY_USER: i64 = 2;

/// The `AthenaError$ErrorType` published for a DDL task the metastore refused.
const ERROR_TYPE_DDL_TASK: i64 = 1006;

/// The serialization library an Iceberg table's storage descriptor carries.
const ICEBERG_SERDE: &str = "org.apache.iceberg.mr.hive.HiveIcebergSerDe";

/// The `InputFormat` an Iceberg table's storage descriptor carries.
const ICEBERG_INPUT_FORMAT: &str = "org.apache.iceberg.mr.hive.HiveIcebergInputFormat";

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

/// One awsJson1_1 call to `service`, and its HTTP status and parsed body.
async fn call(
    router: &MultiServiceRouter,
    service: &str,
    target: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target}.{operation}"))
        .header("authorization", authorization(service))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Glue call that must answer 200.
async fn glue_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = call(router, "glue", "AWSGlue", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Glue {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One Athena call that must answer 200.
async fn athena_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = call(router, "athena", "AmazonAthena", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// Write one object into [`BUCKET`].
async fn put_object(router: &MultiServiceRouter, case: &str, key: &str, body: Vec<u8>) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("/{BUCKET}/{key}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: writing s3://{BUCKET}/{key} must succeed, got {}",
        response.status()
    );
}

/// Create the bucket and the database every suite here starts from.
async fn given_bucket_and_database(router: &MultiServiceRouter, case: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("/{BUCKET}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: creating s3://{BUCKET} must succeed, got {}",
        response.status()
    );
    glue_ok(
        router,
        case,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
}

/// Submit `sql` and answer the `QueryExecutionId` it minted.
async fn start(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
    let started = athena_ok(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "QueryExecutionContext": { "Database": DATABASE, "Catalog": "awsdatacatalog" },
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;
    started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {started}"))
        .to_string()
}

/// Poll `id` until its execution is terminal, and answer the whole body: the modelled
/// `QueryExecution` and the flattened projection beside it.
///
/// The CONDITION is what is waited on — every look asks the service what state the execution
/// is in — and the deadline is far above the span a completion is due after, so a loaded host
/// cannot turn a slow run into a failure.
async fn settled(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let state = body["QueryExecution"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state == QUERY_STATE_SUCCEEDED || state == QUERY_STATE_FAILED {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the execution never reached a terminal state, last saw {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Submit every statement of `statements`, then wait for each and assert it SUCCEEDED.
///
/// Every statement is submitted before any of them is polled, so the setup waits out one
/// completion span rather than one per statement.
async fn succeed(router: &MultiServiceRouter, statements: &[String]) {
    let mut started: Vec<(&String, String)> = Vec::new();
    for sql in statements {
        started.push((sql, start(router, sql, sql).await));
    }
    for (sql, id) in started {
        let body = settled(router, sql, &id).await;
        assert_eq!(
            body["QueryExecution"]["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {sql:?}: the statement must succeed, got {}",
            body["QueryExecution"]["Status"]
        );
    }
}

/// The `CREATE EXTERNAL TABLE` that defines the table `written` names over the prefix `at` of
/// this suite's bucket: a delimited-text table of two columns.
fn define_table(written: &str, at: &str) -> String {
    format!(
        "CREATE EXTERNAL TABLE {written} (id int, item string) ROW FORMAT DELIMITED FIELDS \
         TERMINATED BY ',' LOCATION 's3://{BUCKET}/{at}/'"
    )
}

/// One row of the collision table: the FORM the statement names an already-held table in, and
/// the bare name that form resolves to.
struct Named {
    /// What this row is about.
    case: &'static str,
    /// The table as the statement writes it, quoting and qualification included.
    written: String,
    /// The bare name the failure's two texts must carry.
    table: &'static str,
}

/// A definition of a TABLE the data catalog already holds reports the DDL task's line
/// followed by the metastore's already-exists EXCEPTION rendering, carrying the bare table
/// name however the statement spelled it — in both places a read reports the reason — while
/// the error message beside it carries the service's own sentence for the condition.
#[tokio::test]
async fn a_table_collision_reports_the_metastore_exception_for_the_name_the_statement_wrote() {
    let router = emulator();
    given_bucket_and_database(&router, "the lake").await;

    // The rows differ along the form the statement names the table in — on its own against
    // the database the request names, qualified by that database, in double quotes, in
    // backquotes — and along the name itself.
    let rows = [
        Named {
            case: "the table named on its own, against the database the request names",
            written: "z".to_string(),
            table: "z",
        },
        Named {
            case: "the table named qualified by its database",
            written: format!("{DATABASE}.orders_2026"),
            table: "orders_2026",
        },
        Named {
            case: "the table named in double quotes",
            written: format!("\"{DATABASE}\".\"late_arrivals\""),
            table: "late_arrivals",
        },
        Named {
            case: "the table named in backquotes",
            written: format!("`{DATABASE}`.`quarterly_rollup_by_region`"),
            table: "quarterly_rollup_by_region",
        },
    ];


    let definitions: Vec<String> = rows
        .iter()
        .map(|row| define_table(&row.written, row.table))
        .collect();
    succeed(&router, &definitions).await;

    // Each definition submitted a SECOND time, every one of them before any is polled.
    let mut colliding: Vec<(&Named, String)> = Vec::new();
    for (row, sql) in rows.iter().zip(definitions.iter()) {
        colliding.push((row, start(&router, row.case, sql).await));
    }
    for (row, id) in colliding {
        let case = row.case;
        let body = settled(&router, case, &id).await;
        let status = body["QueryExecution"]["Status"].clone();
        assert_eq!(
            status["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {case:?}: the second definition must fail, got {status}"
        );
        assert_eq!(
            (
                status["AthenaError"]["ErrorCategory"].as_i64(),
                status["AthenaError"]["ErrorType"].as_i64(),
            ),
            (Some(ERROR_CATEGORY_USER), Some(ERROR_TYPE_DDL_TASK)),
            "case {case:?}: expected the user category and the DDL task type, got {status}"
        );
        let expected_reason = format!(
            "{DDL_TASK_FAILED} AlreadyExistsException(message:Table {} already exist)",
            row.table
        );
        for (place, actual) in [
            (
                "QueryExecution.Status",
                status["StateChangeReason"].as_str(),
            ),
            (
                "QueryExecutionDetail.Status",
                body["QueryExecutionDetail"]["Status"]["StateChangeReason"].as_str(),
            ),
        ] {
            assert_eq!(
                actual,
                Some(expected_reason.as_str()),
                "case {case:?}: expected {place}.StateChangeReason {expected_reason:?}, got \
                 {actual:?}"
            );
        }
        let expected_message = format!("Table {} already exists.", row.table);
        assert_eq!(
            status["AthenaError"]["ErrorMessage"].as_str(),
            Some(expected_message.as_str()),
            "case {case:?}: expected the error message {expected_message:?}, got {status}"
        );
    }
}

/// The collision of a DATABASE the catalog already holds is the contrast: the same task line,
/// followed by the metastore's BARE sentence rather than an exception rendering — so the
/// wrapper the table condition reports is that condition's own wording and not a shape every
/// already-held object is reported in.
#[tokio::test]
async fn a_database_collision_reports_the_bare_sentence_without_an_exception_wrapper() {
    let router = emulator();
    given_bucket_and_database(&router, "the lake").await;

    let case = "a second CREATE DATABASE naming the database the catalog holds";
    let id = start(&router, case, &format!("CREATE DATABASE {DATABASE}")).await;
    let body = settled(&router, case, &id).await;
    let status = body["QueryExecution"]["Status"].clone();
    assert_eq!(
        status["State"].as_str(),
        Some(QUERY_STATE_FAILED),
        "case {case:?}: the second definition must fail, got {status}"
    );
    let expected_reason = format!("{DDL_TASK_FAILED} Database {DATABASE} already exists");
    for (place, actual) in [
        (
            "QueryExecution.Status",
            status["StateChangeReason"].as_str(),
        ),
        (
            "QueryExecutionDetail.Status",
            body["QueryExecutionDetail"]["Status"]["StateChangeReason"].as_str(),
        ),
    ] {
        assert_eq!(
            actual,
            Some(expected_reason.as_str()),
            "case {case:?}: expected {place}.StateChangeReason {expected_reason:?}, got \
             {actual:?}"
        );
    }
    assert!(
        !expected_reason.contains("AlreadyExistsException"),
        "case {case:?}: the database condition carries no exception rendering, got \
         {expected_reason:?}"
    );
}

/// The METADATA DOCUMENT of an Iceberg table at `location` that has committed NOTHING:
/// Iceberg's own "no current snapshot" value and an empty snapshot list, which is the
/// document a create of such a table leaves behind.
fn uncommitted_metadata(location: &str) -> Vec<u8> {
    let document = json!({
        "format-version": 2,
        "table-uuid": "3d1f5c6a-7b8e-4c2d-9a0b-1c2d3e4f5a6b",
        "location": location.trim_end_matches('/'),
        "last-sequence-number": 0,
        "last-updated-ms": 1_767_225_600_000_i64,
        "last-column-id": 2,
        "current-schema-id": 0,
        "schemas": [{
            "type": "struct",
            "schema-id": 0,
            "fields": [
                { "id": 1, "name": "item_id", "required": false, "type": "long" },
                { "id": 2, "name": "name", "required": false, "type": "string" },
            ],
        }],
        "default-spec-id": 0,
        "partition-specs": [{ "spec-id": 0, "fields": [] }],
        "last-partition-id": 999,
        "default-sort-order-id": 0,
        "sort-orders": [{ "order-id": 0, "fields": [] }],
        "properties": {},
        "current-snapshot-id": -1,
        "refs": {},
        "snapshots": [],
        "snapshot-log": [],
        "metadata-log": [],
    });
    serde_json::to_vec(&document).expect("the metadata document serializes")
}

/// Register `table` as an Iceberg table whose metadata document the object store holds: the
/// marker property an engine that writes such a table records, the pointer to that document,
/// and Iceberg's own storage descriptor.
async fn given_uncommitted_iceberg_table(router: &MultiServiceRouter, case: &str, table: &str) {
    let location = format!("s3://{BUCKET}/{table}/");
    let key = format!("{table}/metadata/00000-{table}.metadata.json");
    put_object(router, case, &key, uncommitted_metadata(&location)).await;
    glue_ok(
        router,
        case,
        "CreateTable",
        &json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": table,
                "TableType": "EXTERNAL_TABLE",
                "Parameters": {
                    "table_type": "ICEBERG",
                    "metadata_location": format!("s3://{BUCKET}/{key}"),
                    "format-version": "2",
                },
                "StorageDescriptor": {
                    "Location": location,
                    "Columns": [
                        { "Name": "item_id", "Type": "bigint" },
                        { "Name": "name", "Type": "string" },
                    ],
                    "InputFormat": ICEBERG_INPUT_FORMAT,
                    "SerdeInfo": { "SerializationLibrary": ICEBERG_SERDE },
                },
            },
        }),
    )
    .await;
}

/// One row of the scan-accounting table: a statement, and how many rows of stored data its
/// plan had to read to answer it.
struct Scan {
    /// What this row is about.
    case: &'static str,
    /// The statement submitted.
    sql: String,
    /// The rows the plan read out of the data files it reached — NOT the rows it answered
    /// with. Zero for a plan that reached no data file at all, whose byte counters must then
    /// be zero as well; above zero for one that did read a file, whose byte counters must
    /// then be above zero too.
    read_rows: i64,
}

/// The records the one stocked table of the scan suite holds, as its delimited-text object
/// stores them.
const STOCKED_RECORDS: &str = "1,desk\n2,lamp\n3,chair\n";

/// The scan counters report the data the PLAN read: zero in all four for a plan that reached
/// no data file, and what the read went through for one that did — never the rows the
/// statement answered with.
#[tokio::test]
async fn the_scan_counters_report_the_data_the_plan_read() {
    let router = emulator();
    let case = "the lake";
    given_bucket_and_database(&router, case).await;

    // A table of an open table format that has committed nothing, with a data object already
    // sitting under its location: no snapshot of the table names that object, so no plan over
    // the table reaches it. Its bytes are never decoded, which is why any bytes will do here.
    given_uncommitted_iceberg_table(&router, case, "minted").await;
    put_object(
        &router,
        case,
        "minted/data/part-0.parquet",
        b"an object no snapshot of the table names".to_vec(),
    )
    .await;

    // Two delimited-text tables: one whose location holds nothing at all, and one holding a
    // single object of three records.
    succeed(
        &router,
        &[
            define_table(&format!("{DATABASE}.empty_location"), "empty_location"),
            define_table(&format!("{DATABASE}.stocked"), "stocked"),
        ],
    )
    .await;
    put_object(
        &router,
        case,
        "stocked/part-0.csv",
        STOCKED_RECORDS.as_bytes().to_vec(),
    )
    .await;

    let stocked_rows = 3;
    let rows = vec![
        Scan {
            case: "an aggregate over a table nothing has committed to, an object already at \
                   its location",
            sql: format!("SELECT count(*) AS n FROM \"{DATABASE}\".\"minted\""),
            read_rows: 0,
        },
        Scan {
            case: "a projection over that same table",
            sql: format!("SELECT item_id, name FROM \"{DATABASE}\".\"minted\""),
            read_rows: 0,
        },
        Scan {
            case: "a read of a table whose location holds no object at all",
            sql: format!("SELECT id, item FROM \"{DATABASE}\".\"empty_location\""),
            read_rows: 0,
        },
        Scan {
            case: "a statement naming no relation at all",
            sql: "SELECT 1 AS one".to_string(),
            read_rows: 0,
        },
        Scan {
            case: "a projection over a table whose location holds one object of three records",
            sql: format!("SELECT id, item FROM \"{DATABASE}\".\"stocked\""),
            read_rows: stocked_rows,
        },
        Scan {
            case: "an aggregate over that same table, which answers one row from three",
            sql: format!("SELECT count(*) AS n FROM \"{DATABASE}\".\"stocked\""),
            read_rows: stocked_rows,
        },
    ];

    let mut started: Vec<(&Scan, String)> = Vec::new();
    for row in &rows {
        started.push((row, start(&router, row.case, &row.sql).await));
    }
    for (row, id) in started {
        let case = row.case;
        let body = settled(&router, case, &id).await;
        assert_eq!(
            body["QueryExecution"]["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: {} must succeed, got {}",
            row.sql,
            body["QueryExecution"]["Status"]
        );
        let statistics = body["QueryExecution"]["Statistics"].clone();
        let stats = body["QueryExecutionDetail"]["Stats"].clone();
        let scanned = statistics["DataScannedInBytes"].as_i64();
        if row.read_rows == 0 {
            assert_eq!(
                scanned,
                Some(0),
                "case {case:?}: a plan that reached no data file scans nothing, got \
                 {statistics}"
            );
        } else {
            assert!(
                scanned.is_some_and(|bytes| bytes > 0),
                "case {case:?}: a plan that read a data file reports what it read, got \
                 {statistics}"
            );
        }
        assert_eq!(
            stats["ProcessedBytes"].as_i64(),
            scanned,
            "case {case:?}: Stats.ProcessedBytes is the same measure as \
             DataScannedInBytes {scanned:?}, got {stats}"
        );
        assert_eq!(
            (
                stats["ProcessedRows"].as_i64(),
                stats["ProcessedInputRows"].as_i64(),
            ),
            (Some(row.read_rows), Some(row.read_rows)),
            "case {case:?}: expected {} row(s) processed, got {stats}",
            row.read_rows
        );
    }
}

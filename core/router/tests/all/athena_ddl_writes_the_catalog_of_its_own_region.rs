// SPDX-License-Identifier: CC0-1.0

//! WHICH Data Catalog a DDL statement submitted to Athena writes — driven across the three
//! services the question spans, mounted on ONE engine exactly as `core/router/src/lib.rs`
//! mounts them.
//!
//! RULE: the AWS Glue Data Catalog is REGIONAL, and a statement Athena runs reaches the
//! catalog of the Region the submission itself was served in, so the database and the table
//! a DDL statement registers are records of THAT Region's catalog — read back, listed and
//! dropped through Glue's own endpoint in the same Region — and a drop performed through a
//! statement removes the record every reader of that catalog was seeing.
//!
//! Two crates have to agree for that to hold (Athena compiles and runs the statement, Glue
//! holds the catalog it writes), so the suite lives here rather than in either of them.
//!
//! The rows differ along what the rule generalises over: the Region the submission is signed
//! for, and the form of the identifier the statement names its database and table by (an
//! unquoted name, a back-quoted name carrying a hyphen, a name written in mixed case).
//!
//! Nothing here asserts a value this emulator invented: every expectation is built from the
//! statement that was submitted, and every record is read back through Glue's own
//! `GetDatabase`, `GetDatabases`, `GetTable` and `GetTables`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// How long a query is given to settle, and how often it is looked at while it has not.
/// Generous next to the span a submission's completion falls due after, so a loaded host is
/// never the thing that trips it.
const PATIENCE: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(25);

/// The states a query has not finished in.
const NOT_FINISHED: [&str; 2] = ["QUEUED", "RUNNING"];

/// Where every query here writes its results, and the storage the tables are registered
/// over.
const RESULTS_LOCATION: &str = "s3://athena-regional-catalog-results/results/";
const DATA_LOCATION: &str = "s3://athena-regional-catalog-data/events/";

/// The error class Glue answers a read of a record its catalog does not hold with.
const NOT_FOUND_CLASS: &str = "EntityNotFoundException";

/// Athena and Glue over ONE shared engine, with the buckets the statements name held in the
/// object store that engine carries.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    crate::athena_results_bucket::hold_results_bucket(&engine, RESULTS_LOCATION);
    crate::athena_results_bucket::hold_results_bucket(&engine, DATA_LOCATION);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        engine,
    ));
    router
}

/// One Glue call (`awsJson1_1` under the target prefix `AWSGlue`), signed for `region`, as
/// its status and body.
async fn glue(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("glue.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSGlue.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/glue/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=not-verified"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Athena call signed for `region`, as its status and body.
async fn athena(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = crate::athena_rest_wire::athena_request(region, "AKIDEXAMPLE", operation, body);
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Submit `sql` in `region` and run it to its terminal state, answering what Athena reports
/// for it then.
async fn run(router: &MultiServiceRouter, region: &str, sql: &str, case: &str) -> Value {
    let (status, started) = athena(
        router,
        region,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "ResultConfiguration": { "OutputLocation": RESULTS_LOCATION },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {sql:?} to be accepted, got {status} with {started:?}"
    );
    let id = started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueryExecutionId in {started:?}"))
        .to_string();
    let began = Instant::now();
    loop {
        let (status, reported) = athena(
            router,
            region,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to be readable, got {status} with {reported:?}"
        );
        let state = reported["QueryExecution"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !NOT_FINISHED.contains(&state.as_str()) {
            return reported;
        }
        assert!(
            began.elapsed() < PATIENCE,
            "case {case:?}: expected {sql:?} to settle within {PATIENCE:?}, got {reported:?}"
        );
        ::tokio::time::sleep(LOOK).await;
    }
}

/// Run `sql` and require that it SUCCEEDED.
async fn succeeds(router: &MultiServiceRouter, region: &str, sql: &str, case: &str) {
    let reported = run(router, region, sql, case).await;
    assert_eq!(
        reported["QueryExecution"]["Status"]["State"].as_str(),
        Some("SUCCEEDED"),
        "case {case:?}: expected {sql:?} to succeed, got {reported:?}"
    );
}

/// One row: the Region the submission is signed for, and the database and table the
/// statement names, as the statement WRITES the identifier and as the catalog holds it.
struct Row {
    case: &'static str,
    region: &'static str,
    /// The identifier as a statement writes it — back quotes and all.
    written_database: &'static str,
    written_table: &'static str,
    /// The name the catalog holds the record under, which is the identifier unquoted and
    /// folded the way the query layer folds every identifier it reports.
    database: &'static str,
    table: &'static str,
}

/// The rows: the same rule over three Regions and three identifier forms.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an unquoted name, in the Region an unsigned call is served in",
            region: "us-east-1",
            written_database: "ddl_regional_db",
            written_table: "ddl_regional_table",
            database: "ddl_regional_db",
            table: "ddl_regional_table",
        },
        Row {
            case: "a back-quoted name carrying a hyphen, in another Region",
            region: "us-west-2",
            written_database: "`ddl-regional-db`",
            written_table: "`ddl-regional-table`",
            database: "ddl-regional-db",
            table: "ddl-regional-table",
        },
        Row {
            case: "a name written in mixed case, in a third Region",
            region: "eu-central-1",
            written_database: "DdlRegionalDb",
            written_table: "DdlRegionalTable",
            database: "ddlregionaldb",
            table: "ddlregionaltable",
        },
    ]
}

/// A `CREATE DATABASE` Athena ran is a record of the catalog of the Region the submission
/// was served in: Glue's own read, and its listing, report it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ddl_database_is_held_by_the_catalog_of_the_submissions_region() {
    let router = emulator();
    for row in rows() {
        let case = row.case;
        succeeds(
            &router,
            row.region,
            &format!("CREATE DATABASE {}", row.written_database),
            case,
        )
        .await;

        let (status, read) = glue(
            &router,
            row.region,
            "GetDatabase",
            &json!({ "Name": row.database }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the catalog of {} to hold {:?}, got {status} with {read:?}",
            row.region, row.database
        );
        assert_eq!(
            read["Database"]["Name"].as_str(),
            Some(row.database),
            "case {case:?}: expected the database the statement named, got {read:?}"
        );

        let (status, listed) = glue(&router, row.region, "GetDatabases", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing to be served, got {status} with {listed:?}"
        );
        let names: Vec<&str> = listed["DatabaseList"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry["Name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            names.contains(&row.database),
            "case {case:?}: expected {:?} among the databases of {}, got {names:?}",
            row.database,
            row.region
        );
    }
}

/// The TABLE such a statement registers is a record of that same catalog, and the
/// statement's own drop removes what every reader of it was seeing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ddl_table_is_held_and_dropped_in_the_catalog_of_the_submissions_region() {
    let router = emulator();
    for row in rows() {
        let case = row.case;
        succeeds(
            &router,
            row.region,
            &format!("CREATE DATABASE {}", row.written_database),
            case,
        )
        .await;
        succeeds(
            &router,
            row.region,
            &format!(
                "CREATE EXTERNAL TABLE {}.{} (id bigint, name string) LOCATION '{DATA_LOCATION}'",
                row.written_database, row.written_table
            ),
            case,
        )
        .await;

        let (status, read) = glue(
            &router,
            row.region,
            "GetTable",
            &json!({ "DatabaseName": row.database, "Name": row.table }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the catalog of {} to hold the table, got {status} with \
             {read:?}",
            row.region
        );
        assert_eq!(
            read["Table"]["DatabaseName"].as_str(),
            Some(row.database),
            "case {case:?}: expected the table to belong to the database the statement named, \
             got {read:?}"
        );

        let (status, listed) = glue(
            &router,
            row.region,
            "GetTables",
            &json!({ "DatabaseName": row.database }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the table listing to be served, got {status} with {listed:?}"
        );
        let names: Vec<&str> = listed["TableList"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry["Name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            names,
            vec![row.table],
            "case {case:?}: expected the listing to report the registered table, got {listed:?}"
        );

        // The drop a statement performs is the drop the catalog performs: what Glue was
        // reporting is gone from its read afterwards.
        succeeds(
            &router,
            row.region,
            &format!("DROP DATABASE {} CASCADE", row.written_database),
            case,
        )
        .await;
        let (status, gone) = glue(
            &router,
            row.region,
            "GetDatabase",
            &json!({ "Name": row.database }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the dropped database to be absent, got {status} with \
             {gone:?}"
        );
        assert!(
            gone.to_string().contains(NOT_FOUND_CLASS),
            "case {case:?}: expected {NOT_FOUND_CLASS}, got {gone:?}"
        );
    }
}

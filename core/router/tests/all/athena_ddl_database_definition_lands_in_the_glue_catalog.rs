// SPDX-License-Identifier: CC0-1.0

//! WHAT a Data Catalog record an Athena DDL statement wrote HOLDS, read back through AWS
//! Glue — driven across the two services the question spans, mounted on ONE engine exactly
//! as `core/router/src/lib.rs` mounts them.
//!
//! RULE: the catalog Athena's `AwsDataCatalog` addresses IS the AWS Glue Data Catalog, so a
//! DDL statement that settled SUCCEEDED is a catalog WRITE: the database a
//! `CREATE DATABASE`/`CREATE SCHEMA` defined is a record Glue's own `GetDatabase` reports
//! with the statement's `COMMENT` as its `Description` and its `LOCATION` as its
//! `LocationUri` — each member reported only when the statement carried that clause, and its
//! `WITH DBPROPERTIES` entries as the database's `Parameters` — the table a
//! `CREATE EXTERNAL TABLE` defined in it is a record Glue's own `GetTable` reports with the
//! columns and the storage location the statement declared, and the `DROP DATABASE` removes
//! both, after which Glue answers that name `EntityNotFoundException` (HTTP 400). Nothing a
//! statement did not state is invented: a clause the statement omitted leaves its member
//! absent.
//!
//! Two crates have to agree for that to hold (Athena compiles and runs the statement, Glue
//! holds the catalog it writes and answers the reads), so the suite lives here rather than in
//! either of them.
//!
//! The rows differ along what the rule generalises over: WHICH optional clauses the
//! definition carries (a comment alone, a location alone, both beside properties, neither),
//! the form of the identifier the statement names (unquoted, back-quoted with a hyphen, mixed
//! case), whether the location is written with a trailing separator, and the columns the
//! table declares.
//!
//! Nothing here asserts a value this emulator invented: every expectation is built from the
//! statement that was submitted, and every record is read back over Glue's own wire.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The ONE reader of an `awsJson` refusal this binary already shares.
use crate::appstream_app_block_builder_role_trust::{error_code, error_message};

/// The Region every call here is signed for. The catalog is regional, which
/// `crate::athena_ddl_writes_the_catalog_of_its_own_region` is about; here one Region is
/// enough, because the question is what the record HOLDS.
const REGION: &str = "us-east-1";

/// How long a query is given to settle, and how often it is looked at while it has not.
/// Generous next to the span a submission's completion falls due after, so a loaded host is
/// never the thing that trips it.
const PATIENCE: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(25);

/// The states a query has not finished in.
const NOT_FINISHED: [&str; 2] = ["QUEUED", "RUNNING"];

/// Where every query here writes its results, and the storage the tables and the databases
/// name.
const RESULTS_LOCATION: &str = "s3://athena-ddl-glue-definition-results/results/";
const DATA_BUCKET: &str = "athena-ddl-glue-definition-data";

/// The error class Glue answers a read of a record its catalog does not hold with, and the
/// status its model gives that error.
const NOT_FOUND_CLASS: &str = "EntityNotFoundException";
const NOT_FOUND_STATUS: u16 = 400;

/// Athena and Glue over ONE shared engine, with the buckets the statements name held in the
/// object store that engine carries.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    crate::athena_results_bucket::hold_results_bucket(&engine, RESULTS_LOCATION);
    crate::athena_results_bucket::hold_results_bucket(&engine, &format!("s3://{DATA_BUCKET}/"));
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

/// One Glue call (`awsJson1_1` under the target prefix `AWSGlue`), as its status and body.
async fn glue(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("glue.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSGlue.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/glue/aws4_request, \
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

/// One Athena call, as its status and body.
async fn athena(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = crate::athena_rest_wire::athena_request(REGION, "AKIDEXAMPLE", operation, body);
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Submit `sql`, run it to its terminal state and require that it SUCCEEDED: a statement
/// that did not settle SUCCEEDED says nothing about what the catalog holds.
async fn succeeds(router: &MultiServiceRouter, sql: &str, case: &str) {
    let (status, started) = athena(
        router,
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
    let reported = loop {
        let (status, reported) =
            athena(router, "GetQueryExecution", &json!({ "QueryExecutionId": id })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to be readable, got {status} with {reported:?}"
        );
        let state = reported["QueryExecution"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !NOT_FINISHED.contains(&state.as_str()) {
            break reported;
        }
        assert!(
            began.elapsed() < PATIENCE,
            "case {case:?}: expected {sql:?} to settle within {PATIENCE:?}, got {reported:?}"
        );
        ::tokio::time::sleep(LOOK).await;
    };
    assert_eq!(
        reported["QueryExecution"]["Status"]["State"].as_str(),
        Some("SUCCEEDED"),
        "case {case:?}: expected {sql:?} to succeed, got {reported:?}"
    );
}

/// The whole sentence Glue refuses a read of a database its catalog does not hold with. The
/// fixed text is written out here so this suite pins the wording rather than reading the
/// service's own constant; the one variable part is the database name, as the catalog keys
/// it.
fn database_not_found_message(database: &str) -> String {
    format!("Database {database} not found.")
}

/// One database definition: the clauses it carries, and what the catalog record it writes
/// therefore holds.
struct DatabaseRow {
    case: &'static str,
    /// The statement, written as a client submits it.
    sql: &'static str,
    /// The name the catalog keys the record under: the identifier unquoted and folded the
    /// way every catalog name is stored.
    database: &'static str,
    /// The `COMMENT` the statement carried, which is the record's `Description`.
    comment: Option<&'static str>,
    /// The `LOCATION` the statement carried, which is the record's `LocationUri` — verbatim,
    /// separator and all.
    location: Option<&'static str>,
    /// The `WITH DBPROPERTIES` entries, which are the record's `Parameters`.
    properties: &'static [(&'static str, &'static str)],
}

/// The rows: the same rule over the four combinations of the two optional clauses, three
/// identifier forms, and a location written with and without a trailing separator.
fn database_rows() -> Vec<DatabaseRow> {
    vec![
        DatabaseRow {
            case: "a comment and no location",
            sql: "CREATE DATABASE ddl_described_db COMMENT 'the delivery records warehouse'",
            database: "ddl_described_db",
            comment: Some("the delivery records warehouse"),
            location: None,
            properties: &[],
        },
        DatabaseRow {
            case: "a location and no comment",
            sql: "CREATE DATABASE ddl_located_db LOCATION \
                  's3://athena-ddl-glue-definition-data/located/'",
            database: "ddl_located_db",
            comment: None,
            location: Some("s3://athena-ddl-glue-definition-data/located/"),
            properties: &[],
        },
        DatabaseRow {
            case: "both clauses beside properties, on a back-quoted name carrying a hyphen",
            sql: "CREATE SCHEMA IF NOT EXISTS `ddl-both-db` COMMENT 'two clauses at once' \
                  LOCATION 's3://athena-ddl-glue-definition-data/both' \
                  WITH DBPROPERTIES ('owner' = 'analytics', 'tier' = 'gold')",
            database: "ddl-both-db",
            comment: Some("two clauses at once"),
            location: Some("s3://athena-ddl-glue-definition-data/both"),
            properties: &[("owner", "analytics"), ("tier", "gold")],
        },
        DatabaseRow {
            case: "neither clause, on a name written in mixed case",
            sql: "CREATE DATABASE DdlBareDb",
            database: "ddlbaredb",
            comment: None,
            location: None,
            properties: &[],
        },
    ]
}

/// The database a SUCCEEDED Athena `CREATE DATABASE` defined is a record of the Glue Data
/// Catalog, holding the definition the statement stated and nothing it did not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ddl_database_definition_is_what_glue_reports_for_it() {
    let router = emulator();
    for row in database_rows() {
        let case = row.case;
        succeeds(&router, row.sql, case).await;

        let (status, read) = glue(&router, "GetDatabase", &json!({ "Name": row.database })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the catalog to hold {:?} after the statement SUCCEEDED, \
             got {status} with {read:?}",
            row.database
        );
        let database = &read["Database"];
        assert_eq!(
            database["Name"].as_str(),
            Some(row.database),
            "case {case:?}: expected the database the statement named, got {read:?}"
        );
        assert_eq!(
            database["Description"].as_str(),
            row.comment,
            "case {case:?}: expected the statement's COMMENT as the description, got {:?}",
            database["Description"]
        );
        assert_eq!(
            database["LocationUri"].as_str(),
            row.location,
            "case {case:?}: expected the statement's LOCATION as the location URI, got {:?}",
            database["LocationUri"]
        );
        for (name, value) in row.properties {
            assert_eq!(
                database["Parameters"][*name].as_str(),
                Some(*value),
                "case {case:?}: expected the declared property {name:?} among the parameters, \
                 got {:?}",
                database["Parameters"]
            );
        }
    }
}

/// One table definition: the statement that defines it, and what the catalog record it
/// writes therefore holds.
struct TableRow {
    case: &'static str,
    /// The database the table is defined in, as the statements WRITE it and as the catalog
    /// keys it.
    written_database: &'static str,
    database: &'static str,
    /// The table, as the statements write it and as the catalog keys it.
    written_table: &'static str,
    table: &'static str,
    /// The columns the statement declares, as `(name, type)` — the pairs the catalog's own
    /// `Column$Name`/`Column$Type` hold.
    columns: &'static [(&'static str, &'static str)],
    /// The `LOCATION` the statement declares, and the path the catalog records for it: a
    /// table's storage location is a Hadoop path, so the separator that closed it is not
    /// part of the prefix.
    written_location: &'static str,
    location: &'static str,
}

/// The rows: the same rule over three identifier forms, two column sets and a location
/// written with and without a trailing separator.
fn table_rows() -> Vec<TableRow> {
    vec![
        TableRow {
            case: "unquoted names, a location closed by a separator",
            written_database: "ddl_table_db",
            database: "ddl_table_db",
            written_table: "ddl_delivery_records",
            table: "ddl_delivery_records",
            columns: &[("id", "bigint"), ("delivered_at", "string")],
            written_location: "s3://athena-ddl-glue-definition-data/records/",
            location: "s3://athena-ddl-glue-definition-data/records",
        },
        TableRow {
            case: "back-quoted names carrying a hyphen, a location closed by no separator",
            written_database: "`ddl-table-db`",
            database: "ddl-table-db",
            written_table: "`ddl-delivery-records`",
            table: "ddl-delivery-records",
            columns: &[("edge_location", "string")],
            written_location: "s3://athena-ddl-glue-definition-data/edge",
            location: "s3://athena-ddl-glue-definition-data/edge",
        },
        TableRow {
            case: "names written in mixed case",
            written_database: "DdlTableMixed",
            database: "ddltablemixed",
            written_table: "DdlRecordsMixed",
            table: "ddlrecordsmixed",
            columns: &[("bytes_sent", "int"), ("status", "string")],
            written_location: "s3://athena-ddl-glue-definition-data/mixed/",
            location: "s3://athena-ddl-glue-definition-data/mixed",
        },
    ]
}

/// The external table a SUCCEEDED Athena `CREATE EXTERNAL TABLE` defined is a record of the
/// same catalog — and the `DROP DATABASE` that follows removes what Glue was reporting, so
/// the not-found refusal is the answer only afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_ddl_external_table_is_read_and_dropped_through_glue() {
    let router = emulator();
    for row in table_rows() {
        let case = row.case;
        let columns = row
            .columns
            .iter()
            .map(|(name, kind)| format!("{name} {kind}"))
            .collect::<Vec<String>>()
            .join(", ");
        succeeds(
            &router,
            &format!("CREATE DATABASE {}", row.written_database),
            case,
        )
        .await;
        succeeds(
            &router,
            &format!(
                "CREATE EXTERNAL TABLE {}.{} ({columns}) LOCATION '{}'",
                row.written_database, row.written_table, row.written_location
            ),
            case,
        )
        .await;

        let (status, read) = glue(
            &router,
            "GetTable",
            &json!({ "DatabaseName": row.database, "Name": row.table }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the catalog to hold the table the statement defined, got \
             {status} with {read:?}"
        );
        let table = &read["Table"];
        assert_eq!(
            (table["Name"].as_str(), table["DatabaseName"].as_str()),
            (Some(row.table), Some(row.database)),
            "case {case:?}: expected the table the statement named, in the database it named, \
             got {read:?}"
        );
        let declared: Vec<(String, String)> = table["StorageDescriptor"]["Columns"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["Name"].as_str().unwrap_or_default().to_string(),
                            entry["Type"].as_str().unwrap_or_default().to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let expected: Vec<(String, String)> = row
            .columns
            .iter()
            .map(|(name, kind)| ((*name).to_string(), (*kind).to_string()))
            .collect();
        assert_eq!(
            declared, expected,
            "case {case:?}: expected the columns the statement declared, got {declared:?}"
        );
        assert_eq!(
            table["StorageDescriptor"]["Location"].as_str(),
            Some(row.location),
            "case {case:?}: expected the storage location the statement declared, got {:?}",
            table["StorageDescriptor"]["Location"]
        );

        // The drop a statement performs is the catalog's own drop: what Glue was reporting
        // is gone from BOTH its reads afterwards, and only then is the not-found refusal the
        // right answer.
        succeeds(
            &router,
            &format!("DROP DATABASE {} CASCADE", row.written_database),
            case,
        )
        .await;
        let (status, gone) = glue(&router, "GetDatabase", &json!({ "Name": row.database })).await;
        assert_eq!(
            status, NOT_FOUND_STATUS,
            "case {case:?}: expected the dropped database to be absent, got {status} with \
             {gone:?}"
        );
        assert_eq!(
            error_code(&gone),
            NOT_FOUND_CLASS,
            "case {case:?}: expected {NOT_FOUND_CLASS}, got {gone:?}"
        );
        assert_eq!(
            error_message(&gone),
            database_not_found_message(row.database),
            "case {case:?}: expected the catalog's own not-found sentence, got {gone:?}"
        );
        let (status, gone) = glue(
            &router,
            "GetTable",
            &json!({ "DatabaseName": row.database, "Name": row.table }),
        )
        .await;
        assert_eq!(
            status, NOT_FOUND_STATUS,
            "case {case:?}: expected the dropped table to be absent, got {status} with {gone:?}"
        );
        assert_eq!(
            error_code(&gone),
            NOT_FOUND_CLASS,
            "case {case:?}: expected {NOT_FOUND_CLASS}, got {gone:?}"
        );
    }
}

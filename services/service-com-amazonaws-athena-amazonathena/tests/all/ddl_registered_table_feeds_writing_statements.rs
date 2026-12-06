// SPDX-License-Identifier: CC0-1.0

//! What a statement that WRITES to the object store leaves when the table it reads was
//! registered by Athena's own DDL rather than through the Data Catalog's API.
//!
//! THE RULE UNDER TEST: Athena DDL commits into the ONE data catalog every later statement
//! resolves its names against, so a database and a table a `CREATE DATABASE` / `CREATE
//! EXTERNAL TABLE` that reached SUCCEEDED registered resolve in every following statement
//! that names them — whatever form that name is written in, since the catalog keys a
//! database and a table name case-folded — and that statement runs: it scans the objects at
//! the table's location and leaves what its own form leaves, an `UNLOAD`'s data objects
//! beside the `<QueryExecutionId>-manifest.csv` that lists exactly them, or a `CREATE TABLE
//! … AS`'s one prefix per partition value, which `SHOW PARTITIONS` over the registered table
//! then reports. Athena's `TABLE_NOT_FOUND` failure is reserved for a name the catalog does
//! NOT hold, which is what the same read reports once a `DROP TABLE` has unregistered it —
//! and such a statement writes nothing at all, because the writer is downstream of
//! resolution.
//!
//! Each suite asserts that over a TABLE of inputs rather than one statement: the rows differ
//! along what the rule generalises over — how the DDL wrote the name and how the following
//! statement writes it (back-quoted, double-quoted, unquoted, unqualified under the
//! execution context's database, in another case), the form of the statement that reads the
//! table, and the format it writes.
//!
//! Athena, Glue and Amazon S3 are mounted on ONE shared engine and driven over the wire the
//! production front door uses, so what is asserted is what an SDK client observes: the
//! catalog entries Glue's own reads report, the objects S3 holds, and the executions Athena
//! answers with. Nothing here asserts on the wall clock: a started execution is polled until
//! it is terminal.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::catalog_sql::{
    ERROR_CATEGORY_USER, ERROR_TYPE_ENTITY_NOT_FOUND, ERROR_TYPE_PATH_ALREADY_EXISTS,
};
use service_com_amazonaws_athena_amazonathena::state::{
    DATA_MANIFEST_SUFFIX, QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the table's data, the statements' output and the query results live in.
const BUCKET: &str = "athena-ddl-written-output";

/// Where every query here writes its results, which is also where a data manifest lands.
const OUTPUT_LOCATION: &str = "s3://athena-ddl-written-output/results/";

/// The database Athena's own `CREATE DATABASE` registers, which every statement below runs
/// in.
const DATABASE: &str = "ddl_lake";

/// The table Athena's own `CREATE EXTERNAL TABLE` registers over [`SOURCE_CSV`].
const SOURCE: &str = "src";

/// The rows the source table holds, as the delimited text its object is written in: three
/// rows over two values of the partitioning column, one of them carrying Hive's own null
/// text so a NULL travels through every statement below.
const SOURCE_CSV: &str = "1,north,2024-01-01\n2,south,2024-01-02\n3,\\N,2024-01-01\n";

/// How many times a poll looks for a terminal execution before giving up, and how long it
/// sleeps between looks. Generous: what is asserted is the state an execution reaches, never
/// how fast the host reached it.
const SETTLE_ATTEMPTS: usize = 1200;

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The rows a result set reports, each a row of values where `None` is the SQL NULL.
type Rows = Vec<Vec<Option<String>>>;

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
/// service: the catalog Glue holds is the catalog Athena's DDL writes and its queries
/// resolve against, and the objects S3 holds are the data those queries read and write.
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

/// One call to `service`, and its HTTP status and parsed body: Athena over its own
/// `restJson1` routes, and every other service over the awsJson1_1 front door it speaks.
async fn call(
    router: &MultiServiceRouter,
    service: &str,
    target: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = if service == "athena" {
        crate::harness::athena_request(crate::harness::ACCOUNT_ACCESS_KEY_ID, operation, body)
    } else {
        crate::harness::aws_json_request(service, target, operation, body)
    };
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Athena call that must answer 200.
async fn athena_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = call(router, "athena", "AmazonAthena", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One Glue call, and its status and body.
async fn glue(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call(router, "glue", "AWSGlue", operation, body).await
}

/// One path-style request to the emulator's Amazon S3 front door.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: Vec<u8>) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// Write one object into [`BUCKET`], which for the bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: &str) {
    let (status, answer) = s3(router, "PUT", path, body.as_bytes().to_vec()).await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: writing s3:/{path} must succeed, got {status} with {answer}"
    );
}

/// The keys the object store holds under `prefix`, sorted.
async fn listed_keys(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let (status, body) = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing s3://{BUCKET}/{prefix} must answer 200, got {status} with {body}"
    );
    let mut keys: Vec<String> = body
        .split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split_once("</Key>"))
        .map(|(key, _)| key.to_string())
        .collect();
    keys.sort();
    keys
}

/// The bytes the object the `s3://` URI `uri` names holds, which must be there.
async fn object_body(router: &MultiServiceRouter, case: &str, uri: &str) -> String {
    let key = uri
        .strip_prefix(&format!("s3://{BUCKET}/"))
        .unwrap_or_else(|| panic!("case {case:?}: expected an object of {BUCKET}, got {uri:?}"));
    let (status, body) = s3(router, "GET", &format!("/{BUCKET}/{key}"), Vec::new()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading {uri} must answer 200, got {status} with {body}"
    );
    body
}

/// Start `sql` in [`DATABASE`] and answer the `QueryExecutionId` it minted.
async fn start(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
    let started = athena_ok(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "QueryExecutionContext": { "Database": DATABASE, "Catalog": "AwsDataCatalog" },
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;
    started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {started}"))
        .to_string()
}

/// The `QueryExecution` of `id` once it is TERMINAL.
///
/// The CONDITION is what is waited on, not a span: every look asks the service what state
/// the execution is in, and the number of looks is far above the span a completion is owed
/// after, so a loaded host cannot turn a slow run into a failure.
async fn settled(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    for _ in 0..SETTLE_ATTEMPTS {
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
            return execution;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the execution {id} never reached a terminal state");
}

/// Assert that `execution` SUCCEEDED.
fn succeeded(case: &str, execution: &Value) {
    assert_eq!(
        execution["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: the execution must succeed, got {}",
        execution["Status"]
    );
}

/// Run `sql` to its terminal state and require it SUCCEEDED.
async fn run_ok(router: &MultiServiceRouter, case: &str, sql: &str) -> Value {
    let id = start(router, case, sql).await;
    let execution = settled(router, case, &id).await;
    succeeded(case, &execution);
    execution
}

/// The `StateChangeReason` and the `AthenaError` classification of a FAILED execution.
fn failure(case: &str, execution: &Value) -> (String, Option<i64>, Option<i64>) {
    assert_eq!(
        execution["Status"]["State"].as_str(),
        Some(QUERY_STATE_FAILED),
        "case {case:?}: the execution must fail, got {}",
        execution["Status"]
    );
    let error = execution["Status"]["AthenaError"].clone();
    (
        execution["Status"]["StateChangeReason"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        error["ErrorCategory"].as_i64(),
        error["ErrorType"].as_i64(),
    )
}

/// The data rows `id` answered with, without the label row a DML result set opens with.
async fn rows_of(router: &MultiServiceRouter, case: &str, id: &str, labelled: bool) -> Rows {
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 100 }),
    )
    .await;
    body["ResultSet"]["Rows"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .skip(usize::from(labelled))
        .map(|row| {
            row["Data"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|datum| datum["VarCharValue"].as_str().map(ToString::to_string))
                .collect()
        })
        .collect()
}

/// The rows the source table holds, as a read of `id, name, dt` reports them.
fn source_rows() -> Rows {
    let row = |id: &str, name: Option<&str>, dt: &str| {
        vec![
            Some(id.to_string()),
            name.map(ToString::to_string),
            Some(dt.to_string()),
        ]
    };
    vec![
        row("1", Some("north"), "2024-01-01"),
        row("2", Some("south"), "2024-01-02"),
        row("3", None, "2024-01-01"),
    ]
}

/// The bucket, the object, and the database and table ATHENA'S OWN DDL registers over it —
/// the starting point of every suite here, and the leg the rule under test begins at.
///
/// The commit is read back through the catalog's OWN API, which is the one store the
/// following statements resolve against: a `CREATE DATABASE` and a `CREATE EXTERNAL TABLE`
/// that reached SUCCEEDED are entries `glue:GetDatabase` and `glue:GetTable` report.
async fn given_a_table_registered_by_ddl(router: &MultiServiceRouter) {
    s3_put(router, "setup", &format!("/{BUCKET}"), "").await;
    s3_put(
        router,
        "setup",
        &format!("/{BUCKET}/{SOURCE}/rows.csv"),
        SOURCE_CSV,
    )
    .await;

    let created = run_ok(
        router,
        "the database definition",
        &format!("CREATE DATABASE `{DATABASE}` LOCATION 's3://{BUCKET}/db/'"),
    )
    .await;
    assert_eq!(
        created["StatementType"].as_str(),
        Some("DDL"),
        "case {:?}: a database definition is a DDL statement, got {created}",
        "the database definition"
    );
    run_ok(
        router,
        "the table definition",
        &format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{SOURCE}` (`id` int, `name` string, \
             `dt` string) ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE \
             LOCATION 's3://{BUCKET}/{SOURCE}/'"
        ),
    )
    .await;

    // The ROUND TRIP: the catalog's own reads report what the DDL committed, which is what
    // makes the name resolvable to every statement that follows.
    let (status, database) = glue(router, "GetDatabase", &json!({ "Name": DATABASE })).await;
    assert_eq!(
        status, 200,
        "case {:?}: the catalog must hold the database the DDL created, got {status} with \
         {database}",
        "the database definition"
    );
    assert_eq!(
        (
            database["Database"]["Name"].as_str().unwrap_or_default(),
            database["Database"]["LocationUri"]
                .as_str()
                .unwrap_or_default()
        ),
        (DATABASE, format!("s3://{BUCKET}/db/").as_str()),
        "case {:?}: the catalog entry must carry the name and the location the DDL \
         declared, got {database}",
        "the database definition"
    );
    let (status, table) = glue(
        router,
        "GetTable",
        &json!({ "DatabaseName": DATABASE, "Name": SOURCE }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: the catalog must hold the table the DDL created, got {status} with {table}",
        "the table definition"
    );
    let columns: Vec<(String, String)> = table["Table"]["StorageDescriptor"]["Columns"]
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
    assert_eq!(
        columns,
        vec![
            ("id".to_string(), "int".to_string()),
            ("name".to_string(), "string".to_string()),
            ("dt".to_string(), "string".to_string()),
        ],
        "case {:?}: the catalog entry must carry the columns the DDL declared, got {table}",
        "the table definition"
    );
}

/// RULE: a table a SUCCEEDED Athena DDL registered is resolved by every following statement
/// that names it, so the read runs over the objects at its location and reports what they
/// hold.
///
/// The rows differ along the FORM the following statement writes the name in — the form the
/// DDL itself used, the two other quotings, no qualification at all (resolved through the
/// execution context's database) and another case, which the catalog folds.
#[tokio::test]
async fn every_name_form_of_a_ddl_registered_table_resolves_in_the_following_read() {
    let router = emulator();
    given_a_table_registered_by_ddl(&router).await;

    // (case, the relation as the statement writes it)
    let cases: Vec<(&str, String)> = vec![
        (
            "a double-quoted qualified name",
            format!("\"{DATABASE}\".\"{SOURCE}\""),
        ),
        (
            "a back-quoted qualified name, as the DDL wrote it",
            format!("`{DATABASE}`.`{SOURCE}`"),
        ),
        ("an unquoted qualified name", format!("{DATABASE}.{SOURCE}")),
        (
            "no qualification at all, under the execution context's database",
            SOURCE.to_string(),
        ),
        (
            "another case, which the catalog folds",
            format!(
                "\"{}\".\"{}\"",
                DATABASE.to_ascii_uppercase(),
                SOURCE.to_ascii_uppercase()
            ),
        ),
    ];

    // Every statement is started first, so the span one completion is owed after elapses
    // once for the whole table instead of once per row.
    let mut started: Vec<(&str, String)> = Vec::new();
    for (case, relation) in &cases {
        let sql = format!("SELECT id, name, dt FROM {relation} ORDER BY id");
        started.push((case, start(&router, case, &sql).await));
    }

    for (case, id) in &started {
        let execution = settled(&router, case, id).await;
        succeeded(case, &execution);
        let actual = rows_of(&router, case, id, true).await;
        assert_eq!(
            actual,
            source_rows(),
            "case {case:?}: expected the rows the table's objects hold, got {actual:?}"
        );
        // The read went to the objects: a scan of them is bytes read, which is what the
        // execution accounts for.
        let scanned = execution["Statistics"]["DataScannedInBytes"].as_i64();
        assert!(
            scanned.is_some_and(|bytes| bytes > 0),
            "case {case:?}: a read of the table's objects must account for the bytes it \
             scanned, got {:?}",
            execution["Statistics"]
        );
    }
}

/// One row of the unload table: the format written and the form the name is written in.
struct Unloaded {
    /// What the row is, which is also the prefix the objects land under.
    case: &'static str,
    /// The `format` property the statement declares.
    format: &'static str,
    /// The relation as the statement writes it.
    relation: String,
}

/// RULE: an `UNLOAD` over a table Athena's own DDL registered runs — the name resolves in
/// the same catalog the DDL wrote — so it writes the rows its query produced as objects
/// under the destination it names, and the execution names a data manifest keyed by its own
/// id that lists exactly those objects. A destination that ALREADY holds objects is refused
/// as the collision it is, and nothing is written over what is there.
///
/// The rows differ along the format written and the form the relation is written in.
#[tokio::test]
async fn an_unload_over_a_ddl_registered_table_writes_its_objects_and_a_manifest() {
    let router = emulator();
    given_a_table_registered_by_ddl(&router).await;

    let cases: Vec<Unloaded> = vec![
        Unloaded {
            case: "parquet",
            format: "PARQUET",
            relation: format!("\"{DATABASE}\".\"{SOURCE}\""),
        },
        Unloaded {
            case: "json",
            format: "JSON",
            relation: format!("`{DATABASE}`.`{SOURCE}`"),
        },
        Unloaded {
            case: "textfile",
            format: "TEXTFILE",
            relation: SOURCE.to_string(),
        },
    ];

    let mut started: Vec<(&Unloaded, String)> = Vec::new();
    for row in &cases {
        let sql = format!(
            "UNLOAD (SELECT id, name FROM {} ORDER BY id) TO 's3://{BUCKET}/unloaded/{}/' \
             WITH (format = '{}')",
            row.relation, row.case, row.format
        );
        started.push((row, start(&router, row.case, &sql).await));
    }

    for (row, id) in &started {
        let case = row.case;
        let execution = settled(&router, case, id).await;
        succeeded(case, &execution);

        let manifest_uri = execution["Statistics"]["DataManifestLocation"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the execution must name a data manifest, got {execution}")
            })
            .to_string();
        assert_eq!(
            manifest_uri,
            format!("{OUTPUT_LOCATION}{id}{DATA_MANIFEST_SUFFIX}"),
            "case {case:?}: the manifest must be keyed by the execution id, got {manifest_uri:?}"
        );

        let listed: BTreeSet<String> = object_body(&router, case, &manifest_uri)
            .await
            .lines()
            .filter(|line| !line.is_empty())
            .map(ToString::to_string)
            .collect();
        let written: BTreeSet<String> = listed_keys(&router, case, &format!("unloaded/{case}/"))
            .await
            .into_iter()
            .map(|key| format!("s3://{BUCKET}/{key}"))
            .collect();
        assert_eq!(
            listed, written,
            "case {case:?}: the manifest must list exactly the objects written, listed \
             {listed:?} and wrote {written:?}"
        );
        assert_eq!(
            written.len(),
            1,
            "case {case:?}: expected the rows written as one object, got {written:?}"
        );
        for object in &written {
            let body = object_body(&router, case, object).await;
            assert!(
                !body.is_empty(),
                "case {case:?}: the object {object} must hold the rows that were written"
            );
        }
        // An unload answers with no rows of its own: what it produced is the objects.
        let rows = rows_of(&router, case, id, false).await;
        assert!(
            rows.is_empty(),
            "case {case:?}: an UNLOAD answers with no rows of its own, got {rows:?}"
        );
    }

    // The SAME statement into the destination the first row filled: the name still resolves,
    // and the statement is refused on the destination instead.
    let case = "a destination the first unload filled";
    let occupied = format!("s3://{BUCKET}/unloaded/parquet/");
    let execution = settled(
        &router,
        case,
        &start(
            &router,
            case,
            &format!(
                "UNLOAD (SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\") TO '{occupied}' \
                 WITH (format = 'PARQUET')"
            ),
        )
        .await,
    )
    .await;
    let (reason, category, error_type) = failure(case, &execution);
    assert_eq!(
        reason,
        format!("HIVE_PATH_ALREADY_EXISTS: Target directory already exists: {occupied}"),
        "case {case:?}: expected the collision on the destination, got {reason:?}"
    );
    assert_eq!(
        (category, error_type),
        (
            Some(i64::from(ERROR_CATEGORY_USER)),
            Some(i64::from(ERROR_TYPE_PATH_ALREADY_EXISTS))
        ),
        "case {case:?}: expected the user-error category and the path-already-exists type, \
         got {}",
        execution["Status"]["AthenaError"]
    );
    let kept = listed_keys(&router, case, "unloaded/parquet/").await;
    assert_eq!(
        kept.len(),
        1,
        "case {case:?}: nothing may be written over what the destination holds, got {kept:?}"
    );
}

/// RULE: a `CREATE TABLE … AS` over a table Athena's own DDL registered runs, writes its
/// rows under the location it names in the Hive layout its `partitioned_by` asks for — one
/// prefix per partition value — and registers the new table over those objects, so
/// `SHOW PARTITIONS` reports exactly the partitions that were written and a read of the new
/// table answers with the rows that went into them.
///
/// The rows differ along how many columns the output is partitioned by: by the one column
/// whose values group the rows, and by none at all.
#[tokio::test]
async fn a_ctas_over_a_ddl_registered_table_lays_out_the_partitions_show_partitions_reports() {
    let router = emulator();
    given_a_table_registered_by_ddl(&router).await;

    // (case, the `partitioned_by` property or none, the partitions SHOW PARTITIONS reports)
    let cases: Vec<(&str, Option<&str>, Vec<&str>)> = vec![
        (
            "partitioned_by_dt",
            Some("partitioned_by = ARRAY['dt']"),
            vec!["dt=2024-01-01", "dt=2024-01-02"],
        ),
        ("whole_output", None, Vec::new()),
    ];

    let mut started: Vec<(&str, &Vec<&str>, String)> = Vec::new();
    for (case, partitioned_by, partitions) in &cases {
        let properties: Vec<String> = ::std::iter::once("format = 'PARQUET'".to_string())
            .chain(partitioned_by.map(ToString::to_string))
            .chain(::std::iter::once(format!(
                "external_location = 's3://{BUCKET}/{case}/'"
            )))
            .collect();
        let sql = format!(
            "CREATE TABLE \"{DATABASE}\".\"{case}\" WITH ({}) AS SELECT id, name, dt FROM \
             `{DATABASE}`.`{SOURCE}`",
            properties.join(", ")
        );
        started.push((case, partitions, start(&router, case, &sql).await));
    }

    let mut reads: Vec<(&str, &Vec<&str>, String, String)> = Vec::new();
    for (case, partitions, id) in &started {
        let execution = settled(&router, case, id).await;
        succeeded(case, &execution);

        // WHERE the objects landed: one directory per partition value for the partitioned
        // output, and the location itself for the whole one.
        let keys = listed_keys(&router, case, &format!("{case}/")).await;
        let directories: BTreeSet<String> = keys
            .iter()
            .map(|key| {
                key.rsplit_once('/')
                    .map_or(String::new(), |(at, _)| at.to_string())
            })
            .collect();
        let expected: BTreeSet<String> = if partitions.is_empty() {
            [(*case).to_string()].into_iter().collect()
        } else {
            partitions
                .iter()
                .map(|partition| format!("{case}/{partition}"))
                .collect()
        };
        assert_eq!(
            directories, expected,
            "case {case:?}: expected the objects under {expected:?}, got {keys:?}"
        );

        reads.push((
            case,
            partitions,
            start(
                &router,
                case,
                &format!("SHOW PARTITIONS \"{DATABASE}\".\"{case}\""),
            )
            .await,
            start(
                &router,
                case,
                &format!("SELECT id, name, dt FROM \"{DATABASE}\".\"{case}\" ORDER BY id"),
            )
            .await,
        ));
    }

    for (case, partitions, show, select) in &reads {
        let execution = settled(&router, case, show).await;
        succeeded(case, &execution);
        let reported: Vec<Vec<Option<String>>> = rows_of(&router, case, show, false).await;
        let expected: Vec<Vec<Option<String>>> = partitions
            .iter()
            .map(|partition| vec![Some((*partition).to_string())])
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected SHOW PARTITIONS to report {expected:?}, got {reported:?}"
        );

        let execution = settled(&router, case, select).await;
        succeeded(case, &execution);
        let actual = rows_of(&router, case, select, true).await;
        assert_eq!(
            actual,
            source_rows(),
            "case {case:?}: expected the rows that were written, got {actual:?}"
        );
    }
}

/// RULE: `TABLE_NOT_FOUND` is reserved for a relation the catalog does NOT hold — a name no
/// DDL registered, and one a `DROP TABLE` unregistered — and such a statement writes
/// nothing, because what writes the objects is downstream of resolving the name. The message
/// carries the code, the line and column the statement wrote the name at and the name
/// qualified by the catalog and the database, with the caller's error category and Athena's
/// entity-not-found type.
///
/// The rows differ along why the name is absent (never registered, and unregistered by a
/// later DDL) and along the statement that reads it — a read, and a statement that would
/// have written objects.
#[tokio::test]
async fn table_not_found_is_reserved_for_a_relation_the_catalog_does_not_hold() {
    let router = emulator();
    given_a_table_registered_by_ddl(&router).await;

    // The control: while the table is registered, the read of it succeeds.
    run_ok(
        &router,
        "the registered table",
        &format!("SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\" ORDER BY id"),
    )
    .await;

    // A name no DDL ever registered, read by a statement that WOULD write objects.
    let absent = "never_registered";
    let unload_absent = format!(
        "UNLOAD (SELECT id, name FROM \"{DATABASE}\".\"{absent}\" ORDER BY id) TO \
         's3://{BUCKET}/vacant/' WITH (format = 'PARQUET')"
    );

    // The same table the DDL registered, after a `DROP TABLE` unregistered it.
    run_ok(
        &router,
        "the table definition dropped",
        &format!("DROP TABLE `{DATABASE}`.`{SOURCE}`"),
    )
    .await;
    let select_dropped = format!("SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\" ORDER BY id");

    // (case, the statement, the relation as it writes it, the table the message names)
    let cases: Vec<(&str, &String, String, &str)> = vec![
        (
            "an unload over a name no DDL registered",
            &unload_absent,
            format!("\"{DATABASE}\".\"{absent}\""),
            absent,
        ),
        (
            "a read of the table a DROP TABLE unregistered",
            &select_dropped,
            format!("\"{DATABASE}\".\"{SOURCE}\""),
            SOURCE,
        ),
    ];

    let mut started: Vec<(&str, String, String)> = Vec::new();
    for (case, sql, written, table) in &cases {
        // Where the statement wrote the name, which is what the message locates: the
        // statements here are one line, so the column is where the relation starts in it.
        let column = sql
            .find(written.as_str())
            .unwrap_or_else(|| panic!("case {case:?}: {written} must appear in {sql}"))
            + 1;
        let expected = format!(
            "TABLE_NOT_FOUND: line 1:{column}: Table 'awsdatacatalog.{DATABASE}.{table}' \
             does not exist"
        );
        started.push((case, expected, start(&router, case, sql).await));
    }

    for (case, expected, id) in &started {
        let execution = settled(&router, case, id).await;
        let (reason, category, error_type) = failure(case, &execution);
        assert_eq!(
            &reason, expected,
            "case {case:?}: expected the refusal {expected:?}, got {reason:?}"
        );
        assert_eq!(
            execution["Status"]["AthenaError"]["ErrorMessage"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: the error message states the same sentence, got {}",
            execution["Status"]["AthenaError"]
        );
        assert_eq!(
            (category, error_type),
            (
                Some(i64::from(ERROR_CATEGORY_USER)),
                Some(i64::from(ERROR_TYPE_ENTITY_NOT_FOUND))
            ),
            "case {case:?}: expected the user-error category and the entity-not-found type, \
             got {}",
            execution["Status"]["AthenaError"]
        );
    }

    // The writer is downstream of resolution: the unload that could not resolve its relation
    // left nothing at the destination it named.
    let vacant = listed_keys(&router, "the destination of the refused unload", "vacant/").await;
    assert!(
        vacant.is_empty(),
        "case {:?}: a statement that could not resolve its relation writes nothing, got \
         {vacant:?}",
        "the destination of the refused unload"
    );
}

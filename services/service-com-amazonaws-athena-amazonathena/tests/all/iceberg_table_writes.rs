// SPDX-License-Identifier: CC0-1.0

//! WRITING a Data Catalog table of the ICEBERG open table format through Athena's own DDL
//! and DML, driven end to end over the same router the emulator boots.
//!
//! THE RULE UNDER TEST: a `CREATE TABLE` whose `TBLPROPERTIES` declare an open table format
//! creates a table OF that format — it materialises the format's own metadata tree under the
//! statement's `LOCATION` and records the pointer to it on the catalog entry it registers — so
//! the table is readable the instant it is created, and every write to it COMMITS a snapshot
//! through that metadata: the data file the write produced, the manifest naming it, the
//! manifest list naming that manifest, and a new metadata document whose current snapshot is
//! the one just committed. The table's own `$snapshots` metadata table then reports that
//! commit log, one row per write, each naming the snapshot it follows.
//!
//! The suites below are TABLES whose rows differ along what the rule generalises over: how
//! the create spells the marker property, the format version it asks for, how many columns of
//! which declared types the table has, whether its location closes with a separator, and how
//! many writes of how many rows the table takes.
//!
//! Nothing here reads the objects by hand: the rows come back through `SELECT` and the commit
//! log through `$snapshots`, so what is asserted is that the metadata this emulator WROTE is
//! metadata its own reader resolves the table through.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket every table keeps its objects in.
const BUCKET: &str = "athena-iceberg-writes";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-iceberg-writes/results/";

/// The database every table here lives in.
const DATABASE: &str = "iceberg_writes";

/// The serialization library an Iceberg table's storage descriptor carries, and the two
/// formats beside it, as the catalog records them for a table of that format.
const ICEBERG_SERDE: &str = "org.apache.iceberg.mr.hive.HiveIcebergSerDe";
/// See [`ICEBERG_SERDE`].
const ICEBERG_INPUT_FORMAT: &str = "org.apache.iceberg.mr.hive.HiveIcebergInputFormat";
/// See [`ICEBERG_SERDE`].
const ICEBERG_OUTPUT_FORMAT: &str = "org.apache.iceberg.mr.hive.HiveIcebergOutputFormat";

/// The table parameters that make a stored entry an Iceberg table.
const TABLE_TYPE_PARAMETER: &str = "table_type";
/// See [`TABLE_TYPE_PARAMETER`].
const METADATA_LOCATION_PARAMETER: &str = "metadata_location";
/// See [`TABLE_TYPE_PARAMETER`].
const FORMAT_VERSION_PARAMETER: &str = "format-version";

/// Iceberg's own "no current snapshot" value, which is what the metadata of a table nothing
/// has committed to states.
const NO_CURRENT_SNAPSHOT: i64 = -1;

/// How long a poll waits for a started query to settle. Generous: what is asserted is that
/// the execution reaches a terminal state, never how fast the host got there.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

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
/// holds are the data Athena reads and writes.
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

/// One Glue call that must succeed.
async fn glue_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = call(router, "glue", "AWSGlue", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Glue {operation} must answer 200, got {status} with {answer}"
    );
    answer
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

/// The bytes the object store holds at `key` of [`BUCKET`].
async fn object_body(router: &MultiServiceRouter, case: &str, key: &str) -> Vec<u8> {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("/{BUCKET}/{key}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: s3://{BUCKET}/{key} must be there, got {}",
        response.status()
    );
    response.body().to_vec()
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

/// Start `sql` and answer its `QueryExecutionId`.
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
        .unwrap_or_else(|| panic!("case {case:?}: expected a query execution id, got {started}"))
        .to_string()
}

/// Poll `id` until its execution is terminal, and answer the whole `QueryExecution` view.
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
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run `sql` to completion and require it to settle SUCCEEDED, answering the execution id.
async fn ran(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
    let id = start(router, case, sql).await;
    let settled = settled(router, case, &id).await;
    assert_eq!(
        settled["QueryExecution"]["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: {sql} must succeed, got {}",
        settled["QueryExecution"]["Status"]
    );
    id
}

/// Run `sql` to completion and answer its data rows: one entry per row, each cell `None`
/// where the datum carries no value and `Some(text)` otherwise.
async fn rows_of(
    router: &MultiServiceRouter,
    case: &str,
    sql: &str,
) -> Vec<Vec<Option<String>>> {
    let id = ran(router, case, sql).await;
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
        // The first row of a DML result set's first page is the column labels.
        .skip(1)
        .map(|row| {
            row["Data"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|datum| {
                    datum["VarCharValue"]
                        .as_str()
                        .map(::std::string::ToString::to_string)
                })
                .collect()
        })
        .collect()
}

/// What the catalog holds for one table.
async fn stored_table(router: &MultiServiceRouter, case: &str, table: &str) -> Value {
    let answer = glue_ok(
        router,
        case,
        "GetTable",
        &json!({ "DatabaseName": DATABASE, "Name": table }),
    )
    .await;
    answer["Table"].clone()
}

/// The `s3://` key of an object at `uri`, for a URI in [`BUCKET`].
fn key_of(case: &str, uri: &str) -> String {
    uri.strip_prefix(&format!("s3://{BUCKET}/"))
        .unwrap_or_else(|| panic!("case {case:?}: {uri} must name an object of s3://{BUCKET}"))
        .to_string()
}

// ---------------------------------------------------------------------------
// The create
// ---------------------------------------------------------------------------

/// One row of the create table: how the statement declares the table, and what its metadata
/// must then state.
struct CreateCase {
    /// What this row is about.
    case: &'static str,
    /// The table the statement defines.
    table: &'static str,
    /// The column list the statement declares, as written.
    columns: &'static str,
    /// The `LOCATION` the statement names, under [`BUCKET`].
    location: &'static str,
    /// The `TBLPROPERTIES` the statement declares, as written.
    properties: &'static str,
    /// The format version the stored entry must then record.
    version: &'static str,
    /// The fields the metadata document's schema must declare, each as its name and the
    /// Iceberg type the declared column maps to.
    fields: &'static [(&'static str, &'static str)],
}

/// An Iceberg create materialises the table's metadata under its location, records the
/// pointer to it, and leaves a table that is readable at once and holds no row.
///
/// The rows differ along what the rule generalises over: the case the marker property and its
/// value are spelled in, the format version the statement asks for, the number and declared
/// types of the columns, and whether the location closes with a separator.
#[::tokio::test]
async fn an_iceberg_create_materialises_the_metadata_the_table_is_read_through() {
    let router = emulator();
    given_bucket_and_database(&router, "iceberg creates").await;

    let cases: Vec<CreateCase> = vec![
        CreateCase {
            case: "the documented bare-name form",
            table: "plain",
            columns: "(id int, name string)",
            location: "s3://athena-iceberg-writes/plain/",
            properties: "('table_type'='ICEBERG', 'format'='parquet')",
            // "The table version for the Iceberg table. Defaults to 2."
            version: "2",
            fields: &[("id", "int"), ("name", "string")],
        },
        CreateCase {
            case: "the marker property and its value in another case",
            table: "folded",
            columns: "(id int, name string)",
            location: "s3://athena-iceberg-writes/folded/",
            properties: "('Table_Type'='iceberg')",
            version: "2",
            fields: &[("id", "int"), ("name", "string")],
        },
        CreateCase {
            case: "a format version the statement asks for itself",
            table: "versioned",
            columns: "(id bigint)",
            location: "s3://athena-iceberg-writes/versioned/",
            properties: "('table_type'='ICEBERG', 'format-version'='1')",
            version: "1",
            fields: &[("id", "long")],
        },
        CreateCase {
            case: "columns of every declared type the schema maps",
            table: "typed",
            columns: "(small smallint, big bigint, text varchar(8), amount double, flag boolean)",
            location: "s3://athena-iceberg-writes/typed/",
            properties: "('table_type'='ICEBERG')",
            version: "2",
            // Hive's `smallint` is Iceberg's 32-bit `int`, its `bigint` is `long` and its
            // `varchar(n)` is `string`; the names the two vocabularies share carry through.
            fields: &[
                ("small", "int"),
                ("big", "long"),
                ("text", "string"),
                ("amount", "double"),
                ("flag", "boolean"),
            ],
        },
        CreateCase {
            case: "a location that closes with no separator",
            table: "unseparated",
            columns: "(id int)",
            location: "s3://athena-iceberg-writes/unseparated",
            properties: "('table_type'='ICEBERG')",
            version: "2",
            fields: &[("id", "int")],
        },
    ];

    for case in &cases {
        ran(
            &router,
            case.case,
            &format!(
                "CREATE TABLE {} {} LOCATION '{}' TBLPROPERTIES {}",
                case.table, case.columns, case.location, case.properties
            ),
        )
        .await;

        // The catalog entry carries the three parameters that make it an Iceberg table, and
        // the storage classes a reader of such an entry resolves the table through.
        let stored = stored_table(&router, case.case, case.table).await;
        let parameters = &stored["Parameters"];
        assert_eq!(
            parameters[TABLE_TYPE_PARAMETER].as_str(),
            Some("ICEBERG"),
            "case {:?}: the entry must be marked as an Iceberg table, got {parameters}",
            case.case
        );
        assert_eq!(
            parameters[FORMAT_VERSION_PARAMETER].as_str(),
            Some(case.version),
            "case {:?}: expected format version {}, got {parameters}",
            case.case,
            case.version
        );
        let descriptor = &stored["StorageDescriptor"];
        assert_eq!(
            (
                descriptor["SerdeInfo"]["SerializationLibrary"].as_str(),
                descriptor["InputFormat"].as_str(),
                descriptor["OutputFormat"].as_str(),
            ),
            (
                Some(ICEBERG_SERDE),
                Some(ICEBERG_INPUT_FORMAT),
                Some(ICEBERG_OUTPUT_FORMAT),
            ),
            "case {:?}: expected Iceberg's own storage classes, got {descriptor}",
            case.case
        );
        let pointer = parameters[METADATA_LOCATION_PARAMETER]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the entry must name its metadata location, got {parameters}",
                    case.case
                )
            })
            .to_string();
        let under = format!("{}/metadata/", case.location.trim_end_matches('/'));
        assert!(
            pointer.starts_with(&under) && pointer.ends_with(".metadata.json"),
            "case {:?}: the metadata must live under the table's location as a \
             .metadata.json, got {pointer}",
            case.case
        );

        // The document that pointer names is really there, and states the table a create has
        // just minted: the version asked for, the declared schema, and no current snapshot.
        let body = object_body(&router, case.case, &key_of(case.case, &pointer)).await;
        let document: Value = serde_json::from_slice(&body).unwrap_or_else(|error| {
            panic!(
                "case {:?}: the metadata object must be a JSON document, got {error}",
                case.case
            )
        });
        assert_eq!(
            document["format-version"].as_i64(),
            case.version.parse::<i64>().ok(),
            "case {:?}: expected format version {}, got {document}",
            case.case,
            case.version
        );
        assert_eq!(
            document["current-snapshot-id"].as_i64(),
            Some(NO_CURRENT_SNAPSHOT),
            "case {:?}: a table nothing has committed to names no current snapshot, got \
             {document}",
            case.case
        );
        let declared: Vec<(String, String)> = document["schemas"][0]["fields"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|field| {
                (
                    field["name"].as_str().unwrap_or_default().to_string(),
                    field["type"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let expected: Vec<(String, String)> = case
            .fields
            .iter()
            .map(|(name, declared)| ((*name).to_string(), (*declared).to_string()))
            .collect();
        assert_eq!(
            declared, expected,
            "case {:?}: expected the schema {expected:?}, got {declared:?}",
            case.case
        );

        // And the table is readable AT ONCE, holding no row: the refusal a `table_type`
        // marker with no metadata location carries is not reachable for a table Athena
        // created.
        let rows = rows_of(
            &router,
            case.case,
            &format!("SELECT * FROM \"{DATABASE}\".\"{}\"", case.table),
        )
        .await;
        assert!(
            rows.is_empty(),
            "case {:?}: a table nothing has committed to holds no row, got {rows:?}",
            case.case
        );
    }
}

// ---------------------------------------------------------------------------
// The writes
// ---------------------------------------------------------------------------

/// One row of the write table: the writes a table takes, and the rows it then holds.
struct WriteCase {
    /// What this row is about.
    case: &'static str,
    /// The table the writes go to.
    table: &'static str,
    /// One `INSERT INTO` per entry, each holding the `(id, name)` records it appends.
    writes: Vec<Vec<(i64, &'static str)>>,
}

impl WriteCase {
    /// The rows the table holds once every write is in, ordered by `id`.
    fn expected(&self) -> Vec<Vec<Option<String>>> {
        let mut rows: Vec<(i64, &str)> = self.writes.iter().flatten().copied().collect();
        rows.sort_by_key(|(id, _)| *id);
        rows.into_iter()
            .map(|(id, name)| vec![Some(id.to_string()), Some(name.to_string())])
            .collect()
    }
}

/// Every write to an Iceberg table commits a SNAPSHOT: the rows it appended are what a later
/// read of the table sees, and the table's own commit log names one snapshot per write as an
/// unbroken parent chain.
///
/// The rows differ along how many writes the table takes and how many records each one holds.
#[::tokio::test]
async fn every_write_to_an_iceberg_table_commits_a_snapshot_a_later_read_resolves() {
    let router = emulator();
    given_bucket_and_database(&router, "iceberg writes").await;

    let cases: Vec<WriteCase> = vec![
        WriteCase {
            case: "one write of one record",
            table: "single",
            writes: vec![vec![(1, "one")]],
        },
        WriteCase {
            case: "one write of three records",
            table: "batched",
            writes: vec![vec![(1, "one"), (2, "two"), (3, "three")]],
        },
        WriteCase {
            case: "two writes",
            table: "twice",
            writes: vec![vec![(1, "one"), (2, "two")], vec![(3, "three")]],
        },
        WriteCase {
            case: "three writes",
            table: "thrice",
            writes: vec![
                vec![(1, "one")],
                vec![(2, "two"), (3, "three")],
                vec![(4, "four")],
            ],
        },
    ];

    for case in &cases {
        ran(
            &router,
            case.case,
            &format!(
                "CREATE TABLE {} (id int, name string) LOCATION \
                 's3://{BUCKET}/{}/' TBLPROPERTIES ('table_type'='ICEBERG', 'format'='parquet')",
                case.table, case.table
            ),
        )
        .await;
        for write in &case.writes {
            let values: Vec<String> = write
                .iter()
                .map(|(id, name)| format!("({id}, '{name}')"))
                .collect();
            ran(
                &router,
                case.case,
                &format!(
                    "INSERT INTO \"{DATABASE}\".\"{}\" VALUES {}",
                    case.table,
                    values.join(", ")
                ),
            )
            .await;
        }

        // What the table holds is every record every write appended, and nothing else.
        let rows = rows_of(
            &router,
            case.case,
            &format!(
                "SELECT id, name FROM \"{DATABASE}\".\"{}\" ORDER BY id",
                case.table
            ),
        )
        .await;
        let expected = case.expected();
        assert_eq!(
            rows, expected,
            "case {:?}: expected the rows {expected:?}, got {rows:?}",
            case.case
        );

        // And the commit log reports one snapshot per write, each following the one before
        // it: the first commit of a table follows none.
        let log = rows_of(
            &router,
            case.case,
            &format!(
                "SELECT CAST(snapshot_id AS varchar) AS sid, CAST(parent_id AS varchar) AS \
                 pid, operation FROM \"{DATABASE}\".\"{}$snapshots\" ORDER BY committed_at",
                case.table
            ),
        )
        .await;
        assert_eq!(
            log.len(),
            case.writes.len(),
            "case {:?}: expected one snapshot per write, got {log:?}",
            case.case
        );
        let mut parent: Option<String> = None;
        for (at, entry) in log.iter().enumerate() {
            let snapshot = entry.first().cloned().flatten();
            assert!(
                snapshot.is_some(),
                "case {:?}: snapshot {at} must carry an id, got {entry:?}",
                case.case
            );
            assert_eq!(
                entry.get(1).cloned().flatten(),
                parent,
                "case {:?}: snapshot {at} must follow the commit before it, got {entry:?}",
                case.case
            );
            assert_eq!(
                entry.get(2).cloned().flatten().as_deref(),
                Some("append"),
                "case {:?}: a write that appends rows commits an append, got {entry:?}",
                case.case
            );
            parent = snapshot;
        }
    }
}

// ---------------------------------------------------------------------------
// The row-level changes, and the snapshots they leave behind
// ---------------------------------------------------------------------------

/// One row of the change table: the statement that changes the rows of a table, what the
/// table holds afterwards, and the commit it made.
struct ChangeCase {
    /// What this row is about.
    case: &'static str,
    /// The table the statement changes.
    table: &'static str,
    /// The statement, with `{t}` standing for the table it addresses.
    change: &'static str,
    /// The rows the table holds once it has run, ordered by `id`.
    after: &'static [(i64, &'static str)],
    /// The `operation` the snapshot it committed carries, or `None` for a statement that
    /// changed no row and so committed nothing.
    operation: Option<&'static str>,
}

/// The rows every table in the change suite starts from, as one write committed them.
const SEEDED: &[(i64, &str)] = &[(1, "one"), (2, "two"), (3, "three")];

/// The rows `records` are as a result set reports them.
fn reported(records: &[(i64, &str)]) -> Vec<Vec<Option<String>>> {
    records
        .iter()
        .map(|(id, name)| vec![Some(id.to_string()), Some((*name).to_string())])
        .collect()
}

/// A row-level `UPDATE` or `DELETE` commits a NEW snapshot of the table, and the snapshot it
/// followed still holds the rows it held: a read pinned to that snapshot sees them.
///
/// The rows differ along which statement changes the table, how many of its rows the statement
/// matches, and whether it matches any at all.
#[::tokio::test]
async fn a_row_level_change_commits_a_snapshot_the_earlier_one_outlives() {
    let router = emulator();
    given_bucket_and_database(&router, "iceberg changes").await;

    let cases: Vec<ChangeCase> = vec![
        ChangeCase {
            case: "an update of one row",
            table: "updated",
            change: "UPDATE {t} SET name = 'changed' WHERE id = 2",
            after: &[(1, "one"), (2, "changed"), (3, "three")],
            operation: Some("overwrite"),
        },
        ChangeCase {
            case: "an update of every row",
            table: "updated_all",
            change: "UPDATE {t} SET name = 'all'",
            after: &[(1, "all"), (2, "all"), (3, "all")],
            operation: Some("overwrite"),
        },
        ChangeCase {
            case: "a delete of one row",
            table: "deleted",
            change: "DELETE FROM {t} WHERE id = 3",
            after: &[(1, "one"), (2, "two")],
            operation: Some("overwrite"),
        },
        ChangeCase {
            case: "a delete of every row",
            table: "deleted_all",
            change: "DELETE FROM {t}",
            after: &[],
            operation: Some("overwrite"),
        },
        ChangeCase {
            case: "an update that matches no row",
            table: "untouched",
            change: "UPDATE {t} SET name = 'never' WHERE id = 99",
            after: SEEDED,
            operation: None,
        },
    ];

    for case in &cases {
        let addressed = format!("\"{DATABASE}\".\"{}\"", case.table);
        ran(
            &router,
            case.case,
            &format!(
                "CREATE TABLE {} (id int, name string) LOCATION 's3://{BUCKET}/{}/' \
                 TBLPROPERTIES ('table_type'='ICEBERG')",
                case.table, case.table
            ),
        )
        .await;
        let values: Vec<String> = SEEDED
            .iter()
            .map(|(id, name)| format!("({id}, '{name}')"))
            .collect();
        ran(
            &router,
            case.case,
            &format!("INSERT INTO {addressed} VALUES {}", values.join(", ")),
        )
        .await;
        let root = snapshot_log(&router, case.case, case.table).await;
        let [(root_id, _, _)] = root.as_slice() else {
            panic!(
                "case {:?}: one write commits one snapshot, got {root:?}",
                case.case
            );
        };
        let root_id = root_id.clone();

        ran(&router, case.case, &case.change.replace("{t}", &addressed)).await;

        // What the table holds now is what the statement left it holding.
        let rows = rows_of(
            &router,
            case.case,
            &format!("SELECT id, name FROM {addressed} ORDER BY id"),
        )
        .await;
        assert_eq!(
            rows,
            reported(case.after),
            "case {:?}: expected the rows {:?}, got {rows:?}",
            case.case,
            case.after
        );

        // And its commit log holds the snapshot the statement committed, following the one
        // the write before it made — or just that one, for a statement that changed nothing.
        let log = snapshot_log(&router, case.case, case.table).await;
        match case.operation {
            Some(operation) => {
                let [(first, _, _), (second, parent, committed)] = log.as_slice() else {
                    panic!(
                        "case {:?}: a statement that changed rows commits a second \
                         snapshot, got {log:?}",
                        case.case
                    );
                };
                assert_eq!(
                    (first.as_str(), parent.as_deref(), committed.as_deref()),
                    (root_id.as_str(), Some(root_id.as_str()), Some(operation)),
                    "case {:?}: the commit must follow the write before it as an \
                     {operation}, got {log:?}",
                    case.case
                );
                assert_ne!(
                    second, first,
                    "case {:?}: every commit is its own snapshot, got {log:?}",
                    case.case
                );
            }
            None => assert_eq!(
                log.len(),
                1,
                "case {:?}: a statement that changed no row commits nothing, got {log:?}",
                case.case
            ),
        }

        // The snapshot the change followed still holds exactly the rows it held, and a read
        // pinned to it sees them under either spelling of the clause.
        for clause in ["FOR VERSION AS OF", "FOR SYSTEM_VERSION AS OF"] {
            let travelled = rows_of(
                &router,
                case.case,
                &format!(
                    "SELECT id, name FROM {addressed} {clause} {root_id} ORDER BY id"
                ),
            )
            .await;
            assert_eq!(
                travelled,
                reported(SEEDED),
                "case {:?}: {clause} {root_id} must still hold the rows that commit wrote, \
                 got {travelled:?}",
                case.case
            );
        }
    }
}

/// The commit log of `table`: one entry per snapshot, each as its id, the snapshot it follows
/// and the operation it carries, oldest first.
async fn snapshot_log(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
) -> Vec<(String, Option<String>, Option<String>)> {
    rows_of(
        router,
        case,
        &format!(
            "SELECT CAST(snapshot_id AS varchar) AS sid, CAST(parent_id AS varchar) AS pid, \
             operation FROM \"{DATABASE}\".\"{table}$snapshots\" ORDER BY committed_at"
        ),
    )
    .await
    .into_iter()
    .map(|row| {
        (
            row.first().cloned().flatten().unwrap_or_default(),
            row.get(1).cloned().flatten(),
            row.get(2).cloned().flatten(),
        )
    })
    .collect()
}

// ---------------------------------------------------------------------------
// What a versioned read is refused for
// ---------------------------------------------------------------------------

/// A read AS OF a snapshot is refused where it names no commit of the table, and where the
/// relation keeps no commits at all.
///
/// The rows differ along what is wrong with the read: the id names no snapshot of a table that
/// has them, and the relation is a Hive table, which keeps none.
#[::tokio::test]
async fn a_versioned_read_is_refused_where_the_relation_holds_no_such_snapshot() {
    let router = emulator();
    let case = "versioned reads";
    given_bucket_and_database(&router, case).await;
    ran(
        &router,
        case,
        &format!(
            "CREATE TABLE lake (id int, name string) LOCATION 's3://{BUCKET}/lake/' \
             TBLPROPERTIES ('table_type'='ICEBERG')"
        ),
    )
    .await;
    ran(
        &router,
        case,
        &format!("INSERT INTO \"{DATABASE}\".\"lake\" VALUES (1, 'one')"),
    )
    .await;
    ran(
        &router,
        case,
        &format!(
            "CREATE EXTERNAL TABLE hive (id int, name string) LOCATION 's3://{BUCKET}/hive/'"
        ),
    )
    .await;

    // (case, the read, what its failure must say)
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "a snapshot id the table's metadata holds no commit for",
            format!("SELECT * FROM \"{DATABASE}\".\"lake\" FOR VERSION AS OF 42"),
            "Iceberg snapshot ID does not exists: 42",
        ),
        (
            "a relation that keeps no snapshots at all",
            format!("SELECT * FROM \"{DATABASE}\".\"hive\" FOR VERSION AS OF 42"),
            "does not support versioned queries",
        ),
    ];

    for (named, sql, expected) in cases {
        let id = start(&router, named, &sql).await;
        let settled = settled(&router, named, &id).await;
        let status = &settled["QueryExecution"]["Status"];
        assert_eq!(
            status["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {named:?}: {sql} must settle FAILED, got {status}"
        );
        let reason = status["StateChangeReason"].as_str().unwrap_or_default();
        assert!(
            reason.contains(expected),
            "case {named:?}: expected a failure saying {expected:?}, got {reason:?}"
        );
    }
}

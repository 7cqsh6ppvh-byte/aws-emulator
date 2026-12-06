// SPDX-License-Identifier: CC0-1.0

//! Athena's CATALOG-METADATA reads, addressed the way an AWS SDK and the AWS CLI address
//! Athena, over databases and tables a client wrote through the Glue Data Catalog — driven
//! across both services, mounted on ONE engine exactly as `core/router/src/lib.rs` mounts
//! them.
//!
//! RULE: a request addressed to a service in the wire form that service's own SDK clients
//! send is resolved to the operation it NAMES and answered by that operation's modelled
//! surface, never by the framework's unroutable-request renderer — so Athena's catalog reads
//! report the Data Catalog's own records: `ListDatabases` names the databases the catalog
//! holds, `ListTableMetadata` the tables of one of them, and `GetTableMetadata` one table's
//! name, type, columns and partition keys, with the stored STORAGE DESCRIPTOR flattened into
//! that table's property set, because `TableMetadata` models no storage descriptor of its own
//! (`smithy_query(query="operation",operation="ListDatabases,ListTableMetadata,
//! GetTableMetadata",model_path="services/service-com-amazonaws-athena-amazonathena/
//! smithy-model/com-amazonaws-athena-amazonathena.json")`: three readonly operations whose
//! only client errors are `InvalidRequestException` and `MetadataException`, both HTTP 400,
//! and whose success status is 200 — no refusal outside that set belongs to them).
//!
//! Two crates have to agree for that to hold (Glue holds the records, Athena projects them),
//! and the wire form is the ROUTER's question rather than any handler's, so the suite lives
//! here rather than in either crate.
//!
//! The one axis it adds is that COMPOSITION — the catalog projection reached in the form an
//! SDK client addresses Athena in, across both crates on one engine, which is the path a
//! client's first metadata call takes. Neither half is re-stated: that every bound operation
//! of that service answers its own modelled surface in that form is
//! `services/service-com-amazonaws-athena-amazonathena/tests/all/rpc_form_operation_census.rs`,
//! and the projection itself, driven over the routes the model binds, is that crate's
//! `tests/all/table_metadata.rs` and `tests/all/metadata_database_listing.rs`. A suite of this
//! binary builds its own request, as every sibling here does: a service crate's own test
//! harness belongs to that crate's test target and is not reachable from this one.
//!
//! The rows differ along what the rule generalises over: how many columns a table carries and
//! whether they carry comments, whether it declares partition keys, which formats and
//! serialization library its storage descriptor names, how many parameters its SerDe carries,
//! whether it carries a storage descriptor at all, which table type it was written with, and
//! which of two databases it belongs to.
//!
//! Nothing here asserts a value this emulator invented: every expectation is built from the
//! `TableInput` the suite itself wrote through Glue, and the two listings are checked against
//! Glue's own `GetDatabases` and `GetTables` for the same records.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is addressed to and signed for.
const REGION: &str = "us-east-1";

/// The catalog name Athena addresses the account's own Glue Data Catalog by.
const CATALOG: &str = "AwsDataCatalog";

/// The `X-Amz-Target` prefix an SDK client names Athena by: the Smithy service shape's local
/// name (`smithy_query(query="service_info",model_path="services/
/// service-com-amazonaws-athena-amazonathena/smithy-model/
/// com-amazonaws-athena-amazonathena.json")`).
const ATHENA_TARGET: &str = "AmazonAthena";

/// The same for Glue, whose model declares that form as its own protocol.
const GLUE_TARGET: &str = "AWSGlue";

/// The two databases this suite writes through Glue, so a listing of one of them is checked
/// against a catalog that holds more than it.
const TEXT_DATABASE: &str = "sdk_metadata_text_db";
const STORED_DATABASE: &str = "sdk_metadata_stored_db";

/// The error code the framework's unroutable-request renderer answers with, which is the
/// symptom this rule rules out: it is outside Athena's modelled response surface altogether.
const UNROUTABLE_CODE: &str = "NotImplemented";

/// The two services this question spans, over ONE shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Pinned off so the suite asserts these services' behaviour rather than the emulator's
    // SigV4 check: the key id below only names the principal a request speaks for.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is the routing
/// key the router claims a request by. Nothing is verified here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// Call one operation in the wire form an AWS SDK and the AWS CLI send — `POST /`, the
/// operation in `X-Amz-Target`, the whole input as a JSON body, whatever binding the service's
/// own model gives each member — and answer with the status and the parsed body.
async fn sdk_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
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

/// The wire error code of an error body, with the shape-id prefix a JSON envelope may carry
/// stripped.
fn error_code(body: &Value) -> String {
    let raw = body["__type"].as_str().unwrap_or("<no __type>");
    raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string()
}

/// One Athena call in that form, required to be answered by the operation it named with that
/// operation's success status.
///
/// The refusal the rule rules out is named on its own, so a regression reads as the routing
/// failure it is rather than as an unexpected status.
async fn athena(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = sdk_call(router, "athena", ATHENA_TARGET, operation, body).await;
    let code = error_code(&answer);
    assert!(
        status != 501 && code != UNROUTABLE_CODE,
        "case {case:?}: expected {operation} to be served by its own handler, got the \
         unroutable-request refusal {status} {code:?} with {answer:?}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {answer:?}"
    );
    answer
}

/// One Glue call in that form, required to succeed.
async fn glue(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = sdk_call(router, "glue", GLUE_TARGET, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Glue's {operation} to answer 200, got {status} with {answer:?}"
    );
    answer
}

/// One row: a table this suite writes through Glue, and the metadata Athena must report for
/// it.
struct Row {
    /// The class of table this row stands for.
    case: &'static str,
    /// The database the table is written into.
    database: &'static str,
    /// The table's name, which is also how every read below addresses it.
    table: &'static str,
    /// The whole `TableInput` the Glue write carries.
    input: Value,
    /// The `TableType` Athena must report, `Null` for a table written without one.
    table_type: Value,
    /// The `Columns` it must report, in order — `Null` where the catalog holds no column list
    /// at all, which is not the same as a list that is empty.
    columns: Value,
    /// The `PartitionKeys` it must report, `Null` for a table that declares none.
    partition_keys: Value,
    /// The whole property set it must report, the flattened storage descriptor included.
    parameters: Value,
}

/// Where a table's data lives, as this suite writes it: one prefix per row, so no two rows
/// could pass by reading each other's record.
const BUCKET: &str = "s3://sdk-metadata-catalog";

/// The tables this suite writes, and what Athena must report for each.
///
/// The property names a storage descriptor contributes are the Hive ones Athena presents a
/// Data Catalog table's storage under — `location`, `inputformat`, `outputformat`,
/// `serde.serialization.lib` and one `serde.param.<name>` per SerDe parameter — which is the
/// only way `TableMetadata` carries them: its members are
/// `Name/CreateTime/LastAccessTime/TableType/Columns/PartitionKeys/Parameters`
/// (`smithy_query(query="shape",shape="TableMetadata",model_path="services/
/// service-com-amazonaws-athena-amazonathena/smithy-model/
/// com-amazonaws-athena-amazonathena.json")`), with no storage descriptor among them, and
/// `Parameters` is "a set of custom key/value pairs for table properties".
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a delimited text table whose properties skip a header line",
            database: TEXT_DATABASE,
            table: "delimited_events",
            input: json!({
                "Name": "delimited_events",
                "TableType": "EXTERNAL_TABLE",
                "Parameters": { "EXTERNAL": "TRUE", "skip.header.line.count": "1" },
                "StorageDescriptor": {
                    "Columns": [
                        { "Name": "event_id", "Type": "string" },
                        { "Name": "amount", "Type": "double", "Comment": "what was charged" },
                    ],
                    "Location": format!("{BUCKET}/delimited_events/"),
                    "InputFormat": "org.apache.hadoop.mapred.TextInputFormat",
                    "OutputFormat":
                        "org.apache.hadoop.hive.ql.io.HiveIgnoreKeyTextOutputFormat",
                    "SerdeInfo": {
                        "SerializationLibrary":
                            "org.apache.hadoop.hive.serde2.lazy.LazySimpleSerDe",
                        "Parameters": { "field.delim": "," },
                    },
                },
            }),
            table_type: json!("EXTERNAL_TABLE"),
            columns: json!([
                { "Name": "event_id", "Type": "string" },
                { "Name": "amount", "Type": "double", "Comment": "what was charged" },
            ]),
            partition_keys: Value::Null,
            parameters: json!({
                "EXTERNAL": "TRUE",
                "skip.header.line.count": "1",
                "location": format!("{BUCKET}/delimited_events/"),
                "inputformat": "org.apache.hadoop.mapred.TextInputFormat",
                "outputformat": "org.apache.hadoop.hive.ql.io.HiveIgnoreKeyTextOutputFormat",
                "serde.serialization.lib":
                    "org.apache.hadoop.hive.serde2.lazy.LazySimpleSerDe",
                "serde.param.field.delim": ",",
            }),
        },
        Row {
            case: "a columnar table with a partition key and two SerDe parameters",
            database: TEXT_DATABASE,
            table: "partitioned_hits",
            input: json!({
                "Name": "partitioned_hits",
                "TableType": "EXTERNAL_TABLE",
                "Parameters": { "classification": "parquet" },
                "PartitionKeys": [
                    { "Name": "dt", "Type": "string", "Comment": "the day" },
                ],
                "StorageDescriptor": {
                    "Columns": [
                        { "Name": "path", "Type": "string" },
                        { "Name": "hits", "Type": "bigint" },
                        { "Name": "ratio", "Type": "decimal(10,2)" },
                    ],
                    "Location": format!("{BUCKET}/partitioned_hits/"),
                    "InputFormat":
                        "org.apache.hadoop.hive.ql.io.parquet.MapredParquetInputFormat",
                    "OutputFormat":
                        "org.apache.hadoop.hive.ql.io.parquet.MapredParquetOutputFormat",
                    "SerdeInfo": {
                        "SerializationLibrary":
                            "org.apache.hadoop.hive.ql.io.parquet.serde.ParquetHiveSerDe",
                        "Parameters": {
                            "serialization.format": "1",
                            "parquet.compression": "SNAPPY",
                        },
                    },
                },
            }),
            table_type: json!("EXTERNAL_TABLE"),
            columns: json!([
                { "Name": "path", "Type": "string" },
                { "Name": "hits", "Type": "bigint" },
                { "Name": "ratio", "Type": "decimal(10,2)" },
            ]),
            partition_keys: json!([
                { "Name": "dt", "Type": "string", "Comment": "the day" },
            ]),
            parameters: json!({
                "classification": "parquet",
                "location": format!("{BUCKET}/partitioned_hits/"),
                "inputformat":
                    "org.apache.hadoop.hive.ql.io.parquet.MapredParquetInputFormat",
                "outputformat":
                    "org.apache.hadoop.hive.ql.io.parquet.MapredParquetOutputFormat",
                "serde.serialization.lib":
                    "org.apache.hadoop.hive.ql.io.parquet.serde.ParquetHiveSerDe",
                "serde.param.serialization.format": "1",
                "serde.param.parquet.compression": "SNAPPY",
            }),
        },
        Row {
            case: "a view, whose columns the catalog holds but whose storage names nothing",
            database: TEXT_DATABASE,
            table: "recent_events",
            input: json!({
                "Name": "recent_events",
                "TableType": "VIRTUAL_VIEW",
                "Parameters": { "comment": "the events of the last day" },
                "StorageDescriptor": {
                    "Columns": [{ "Name": "event_id", "Type": "string" }],
                },
            }),
            table_type: json!("VIRTUAL_VIEW"),
            columns: json!([{ "Name": "event_id", "Type": "string" }]),
            partition_keys: Value::Null,
            parameters: json!({ "comment": "the events of the last day" }),
        },
        Row {
            case: "a table the catalog holds no storage descriptor for at all",
            database: STORED_DATABASE,
            table: "metastore_only",
            input: json!({
                "Name": "metastore_only",
                "TableType": "EXTERNAL_TABLE",
                "Parameters": { "EXTERNAL": "TRUE" },
            }),
            table_type: json!("EXTERNAL_TABLE"),
            columns: Value::Null,
            partition_keys: Value::Null,
            parameters: json!({ "EXTERNAL": "TRUE" }),
        },
        Row {
            case: "a table written with neither a type nor a property of its own",
            database: STORED_DATABASE,
            table: "located_only",
            input: json!({
                "Name": "located_only",
                "StorageDescriptor": { "Location": format!("{BUCKET}/located_only/") },
            }),
            table_type: Value::Null,
            columns: Value::Null,
            partition_keys: Value::Null,
            parameters: json!({ "location": format!("{BUCKET}/located_only/") }),
        },
        Row {
            case: "a table whose own property names a location its storage descriptor holds",
            database: STORED_DATABASE,
            table: "relocated_events",
            input: json!({
                "Name": "relocated_events",
                "TableType": "EXTERNAL_TABLE",
                // A property naming an aspect the storage descriptor itself carries: what the
                // catalog HOLDS for that aspect is the descriptor's value, so that is the one
                // the flattened set reports.
                "Parameters": { "location": format!("{BUCKET}/written_by_hand/") },
                "StorageDescriptor": {
                    "Columns": [{ "Name": "moved", "Type": "boolean" }],
                    "Location": format!("{BUCKET}/relocated_events/"),
                },
            }),
            table_type: json!("EXTERNAL_TABLE"),
            columns: json!([{ "Name": "moved", "Type": "boolean" }]),
            partition_keys: Value::Null,
            parameters: json!({ "location": format!("{BUCKET}/relocated_events/") }),
        },
    ]
}

/// Write every row's database and table through the Data Catalog's own API, the way a client
/// does before it reads any of them through Athena.
async fn write_the_catalog(router: &MultiServiceRouter, rows: &[Row]) {
    for database in [TEXT_DATABASE, STORED_DATABASE] {
        glue(
            router,
            database,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": database } }),
        )
        .await;
    }
    for row in rows {
        glue(
            router,
            row.case,
            "CreateTable",
            &json!({ "DatabaseName": row.database, "TableInput": row.input }),
        )
        .await;
    }
}

/// The tables this suite wrote into `database`, so an agreement between two listings cannot
/// pass by both of them being empty.
fn tables_written(rows: &[Row], database: &str) -> BTreeSet<String> {
    rows.iter()
        .filter(|row| row.database == database)
        .map(|row| row.table.to_string())
        .collect()
}

/// The names a `TableMetadataList` (or any list of records carrying a `Name`) reports.
fn names(entries: &Value) -> BTreeSet<String> {
    entries
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|entry| entry["Name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Athena reports the metadata of each table the Data Catalog holds, addressed in the form its
/// SDK clients send: the table's own name and type, its columns in order, its partition keys,
/// and the stored storage descriptor flattened into its property set.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_tables_metadata_is_the_catalogs_own_record_of_it() {
    let router = emulator();
    let rows = rows();
    write_the_catalog(&router, &rows).await;

    for row in &rows {
        let case = row.case;
        let answer = athena(
            &router,
            case,
            "GetTableMetadata",
            &json!({
                "CatalogName": CATALOG,
                "DatabaseName": row.database,
                "TableName": row.table,
            }),
        )
        .await;
        let metadata = &answer["TableMetadata"];
        assert_eq!(
            metadata["Name"], json!(row.table),
            "case {case:?}: expected the table named {:?}, got {metadata:?}",
            row.table
        );
        for (member, expected) in [
            ("TableType", &row.table_type),
            ("Columns", &row.columns),
            ("PartitionKeys", &row.partition_keys),
            ("Parameters", &row.parameters),
        ] {
            assert_eq!(
                &metadata[member], expected,
                "case {case:?}: expected {member} to be {expected:?}, got {:?} in {metadata:?}",
                metadata[member]
            );
        }
    }
}

/// The listings report exactly the records the Data Catalog holds — the same databases Glue's
/// own listing reports, and per database exactly its own tables, with each entry the same
/// metadata the single-table read answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_listings_report_exactly_what_the_catalog_holds() {
    let router = emulator();
    let rows = rows();
    write_the_catalog(&router, &rows).await;

    let case = "the databases the catalog holds";
    let held = glue(&router, case, "GetDatabases", &json!({})).await;
    let expected = names(&held["DatabaseList"]);
    let listed = athena(
        &router,
        case,
        "ListDatabases",
        &json!({ "CatalogName": CATALOG }),
    )
    .await;
    let actual = names(&listed["DatabaseList"]);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the catalog's own databases {expected:?}, got {actual:?} in \
         {listed:?}"
    );
    for database in [TEXT_DATABASE, STORED_DATABASE] {
        assert!(
            actual.contains(database),
            "case {case:?}: expected the written database {database:?} among {actual:?}"
        );
    }

    for database in [TEXT_DATABASE, STORED_DATABASE] {
        let case = database;
        let held = glue(
            &router,
            case,
            "GetTables",
            &json!({ "DatabaseName": database }),
        )
        .await;
        let expected = names(&held["TableList"]);
        let written = tables_written(&rows, database);
        assert_eq!(
            expected, written,
            "case {case:?}: expected the catalog's own listing to hold the tables this suite \
             wrote {written:?}, got {expected:?}"
        );
        let listed = athena(
            &router,
            case,
            "ListTableMetadata",
            &json!({ "CatalogName": CATALOG, "DatabaseName": database }),
        )
        .await;
        let actual = names(&listed["TableMetadataList"]);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected exactly the tables of that database {expected:?}, got \
             {actual:?} in {listed:?}"
        );

        // Each listed entry is the SAME record the single-table read answers, so one table
        // does not read two ways.
        for entry in listed["TableMetadataList"]
            .as_array()
            .unwrap_or(&Vec::new())
        {
            let table = entry["Name"].as_str().unwrap_or_default().to_string();
            let read = athena(
                &router,
                case,
                "GetTableMetadata",
                &json!({
                    "CatalogName": CATALOG,
                    "DatabaseName": database,
                    "TableName": table,
                }),
            )
            .await;
            assert_eq!(
                &read["TableMetadata"], entry,
                "case {case:?}: expected the listing's entry for {table:?} to be the read's \
                 record, got {entry:?} against {read:?}"
            );
        }
    }
}

/// The same listing walked a page at a time reports the same records: a client paginating it
/// (`MaxResults` with the `NextToken` of the previous page, the paging the model declares for
/// both listings) sees every table of the database and no table twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paginated_listing_walks_every_table_of_the_database_once() {
    let router = emulator();
    let rows = rows();
    write_the_catalog(&router, &rows).await;

    // One page size per row of the class: the smallest page the model allows, a size that
    // divides the database's tables unevenly, and one larger than the whole database.
    for page_size in [1, 2, 50] {
        for database in [TEXT_DATABASE, STORED_DATABASE] {
            let case = &format!("{database} at {page_size} per page");
            let expected = tables_written(&rows, database);

            // The walk is bounded: a listing that answered the same token forever would hang
            // rather than fail, so one page more than the database can fill is the point at
            // which the walk is declared not to end.
            let mut pages_left = expected.len() + 2;
            let mut seen: Vec<String> = Vec::new();
            let mut request = Map::new();
            request.insert("CatalogName".to_string(), json!(CATALOG));
            request.insert("DatabaseName".to_string(), json!(database));
            request.insert("MaxResults".to_string(), json!(page_size));
            loop {
                let page =
                    athena(&router, case, "ListTableMetadata", &Value::Object(request.clone()))
                        .await;
                let entries = page["TableMetadataList"].as_array().cloned().unwrap_or_default();
                assert!(
                    entries.len() <= page_size,
                    "case {case:?}: expected at most {page_size} entries in a page, got {page:?}"
                );
                for entry in &entries {
                    seen.push(entry["Name"].as_str().unwrap_or_default().to_string());
                }
                pages_left = pages_left.checked_sub(1).unwrap_or_else(|| {
                    panic!("case {case:?}: expected the walk to end, got {seen:?} and another page")
                });
                match page["NextToken"].as_str() {
                    Some(token) => {
                        request.insert("NextToken".to_string(), json!(token));
                    }
                    None => break,
                }
            }

            let walked: BTreeSet<String> = seen.iter().cloned().collect();
            assert_eq!(
                walked, expected,
                "case {case:?}: expected the walk to report {expected:?}, got {seen:?}"
            );
            assert_eq!(
                walked.len(),
                seen.len(),
                "case {case:?}: expected no table reported twice, got {seen:?}"
            );
        }
    }
}

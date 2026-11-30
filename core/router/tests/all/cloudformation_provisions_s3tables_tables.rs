// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::S3Tables::Table` really creates that table
//! in Amazon S3 Tables, in the namespace of the table bucket its declaration names.
//!
//! The rule under test: **a resource CloudFormation reports created is created in the service
//! that OWNS it, through that service's own create call — for a CHILD resource, on the parent
//! its declaration names — and every handle the stack publishes for it is one that service
//! answered, so a client's reads of the owning service resolve it and the stack's own deletion
//! removes it there.** A table is the deepest child case of that service: `CreateTable` is
//! addressed by the bucket and the namespace, it MINTS the table's ARN (whose `table/<id>`
//! segment carries an id of that service's own), and `GetTable`, `ListTables` and the
//! maintenance reads then answer for it. Two crates have to agree for that to hold
//! (CloudFormation makes the calls, S3 Tables serves them), so the suite lives here rather
//! than in either one.
//!
//! The rows differ along what the rule generalises over: how many tables one stack declares,
//! whether the declaration gives the table an Iceberg schema or asks for one without metadata,
//! the table name's length at both bounds the owning model publishes for one, the characters
//! it is written with, whether the declaration states the table's maintenance tasks, and the
//! Region deployed in.
//!
//! Every expected value is computed here from what the row declares or read back out of the
//! OWNING service's own record, never out of the answer being checked.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The XML element readers this crate writes ONCE (`tests/all/query_wire.rs`).
use super::query_wire::{opt_element, outputs_of, physical_ids_of};
// The router, the two wire callers, the handle writer and the table bucket ARN form the
// sibling provisioning suites for these types already write: every S3 Tables suite here
// drives the SAME emulator through the same calls and computes a handle the same way.
use super::cloudformation_provisions_s3tables_table_buckets::{
    build_router, cloudformation, label, s3tables, table_bucket_arn,
};

/// How long a poll waits for a stack to reach a terminal status, and how long it waits for
/// the resources a deleted stack held to be gone from their owning service. The create's
/// clock-owed span falls due one transition delay after the call that opened it; both bounds
/// are generous enough that a loaded machine never reads a state that is merely not due yet.
const TERMINAL_WAIT: Duration = Duration::from_secs(20);

/// How often those polls ask, which is how a client watches a stack.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The statuses a `CreateStack` can settle at, as `StackStatus` spells them.
const TERMINAL_STATUSES: &[&str] = &[
    "CREATE_COMPLETE",
    "CREATE_FAILED",
    "ROLLBACK_COMPLETE",
    "ROLLBACK_FAILED",
];

/// The logical ids every template here gives the table bucket and the namespace its tables
/// live in, which the tables of the same stack name as their parents.
const BUCKET: &str = "Bucket";
const NAMESPACE: &str = "Namespace";

/// The output key the bucket's own ARN is published under.
const BUCKET_OUTPUT: &str = "BucketArn";

/// The one open table format `AWS::S3Tables::Table` and `CreateTable$format` admit
/// (`OpenTableFormat`, whose only value is `ICEBERG`).
const TABLE_FORMAT: &str = "ICEBERG";

/// The value `WithoutMetadata` is stated as, which is the only one that property takes.
const WITHOUT_METADATA: &str = "Yes";

/// The bounds `TableName` publishes (`smithy_query(query="shape", shape="TableName")`:
/// `@length(min: 1, max: 255)`, pattern `^[0-9a-z_]*$`), written here so the rows below and
/// the assertions cannot disagree about them.
const TABLE_NAME_MIN: usize = 1;
const TABLE_NAME_MAX: usize = 255;

/// The bounds Amazon S3 Tables publishes for a compaction target file size ("minimum value:
/// 64 MB, maximum value: 512 MB"), so the rows state sizes a put really accepts.
const TARGET_FILE_SIZE_MIN_MB: u64 = 64;
const TARGET_FILE_SIZE_MAX_MB: u64 = 512;

/// A table name of exactly `length` characters, inside the published character set.
fn table_name_of(length: usize) -> String {
    "t".repeat(length)
}

/// The maintenance task names `TableMaintenanceType` publishes, which are the keys
/// `GetTableMaintenanceConfiguration` answers each task's configuration under and the member
/// of `TableMaintenanceSettings` its settings travel in.
const ICEBERG_COMPACTION: &str = "icebergCompaction";
const ICEBERG_SNAPSHOT_MANAGEMENT: &str = "icebergSnapshotManagement";

/// One table a row's template declares.
#[derive(Clone, Debug)]
struct DeclaredTable {
    /// The logical id the template gives it, which is also the output key its `Ref` is
    /// published under.
    logical_id: &'static str,
    /// The `TableName` the template declares.
    name: String,
    /// The columns the declaration gives the table through its `IcebergMetadata`, as
    /// `(name, type, required)`; `None` for a table declared `WithoutMetadata`.
    columns: Option<Vec<(&'static str, &'static str, bool)>>,
    /// The `Compaction` the declaration states, as `(Status, TargetFileSizeMB)`.
    compaction: Option<(&'static str, u64)>,
    /// The `SnapshotManagement` the declaration states, as
    /// `(Status, MinSnapshotsToKeep, MaxSnapshotAgeHours)`.
    snapshots: Option<(&'static str, u64, u64)>,
}

/// One row of the table: a stack, and what the rule says Amazon S3 Tables must then hold.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the estate lives in and the one the
    /// bucket's and the tables' ARNs carry.
    region: &'static str,
    /// The `TableBucketName` the template declares for the parent bucket.
    bucket: &'static str,
    /// The `Namespace` the template declares for the parent namespace.
    namespace: &'static str,
    /// The tables the stack declares, in template order.
    tables: fn() -> Vec<DeclaredTable>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one table declared without metadata, as a deployed estate declares one",
        region: "us-east-1",
        bucket: "tbl-stack-plain",
        namespace: "analytics",
        tables: || {
            vec![DeclaredTable {
                logical_id: "Orders",
                name: "orders".to_string(),
                columns: None,
                compaction: None,
                snapshots: None,
            }]
        },
    },
    Row {
        case: "two tables in one stack, one carrying an Iceberg schema",
        region: "us-west-2",
        bucket: "tbl-stack-schema",
        namespace: "raw_events",
        tables: || {
            vec![
                DeclaredTable {
                    logical_id: "Events",
                    name: "events".to_string(),
                    columns: Some(vec![
                        ("id", "long", true),
                        ("payload", "string", false),
                        ("seen_at", "timestamp", false),
                    ]),
                    compaction: None,
                    snapshots: None,
                },
                DeclaredTable {
                    logical_id: "Raw0",
                    name: "raw_0".to_string(),
                    columns: None,
                    compaction: None,
                    snapshots: None,
                },
            ]
        },
    },
    Row {
        case: "table names at the shortest and longest the published form admits",
        region: "eu-west-1",
        bucket: "tbl-stack-bounds",
        namespace: "bounds",
        tables: || {
            vec![
                DeclaredTable {
                    logical_id: "Shortest",
                    name: table_name_of(TABLE_NAME_MIN),
                    columns: None,
                    compaction: None,
                    snapshots: None,
                },
                DeclaredTable {
                    logical_id: "Longest",
                    name: table_name_of(TABLE_NAME_MAX),
                    columns: None,
                    compaction: None,
                    snapshots: None,
                },
            ]
        },
    },
    Row {
        case: "tables whose maintenance tasks the declaration states, at each published \
               target file size bound",
        region: "ap-southeast-2",
        bucket: "tbl-stack-maintenance",
        namespace: "metrics_2026",
        tables: || {
            vec![
                DeclaredTable {
                    logical_id: "Smallest",
                    name: "compacted_small".to_string(),
                    columns: Some(vec![("id", "int", true)]),
                    compaction: Some(("Enabled", TARGET_FILE_SIZE_MIN_MB)),
                    snapshots: Some(("enabled", 2, 48)),
                },
                DeclaredTable {
                    logical_id: "Largest",
                    name: "compacted_large".to_string(),
                    columns: None,
                    compaction: Some(("enabled", TARGET_FILE_SIZE_MAX_MB)),
                    snapshots: None,
                },
            ]
        },
    },
];

/// The `IcebergMetadata` property one declared table's columns are stated as, in the nesting
/// that resource type publishes (`IcebergSchema.SchemaFieldList`, each column a `Name`, a
/// `Type` and a `Required` flag).
fn iceberg_metadata(columns: &[(&'static str, &'static str, bool)]) -> Value {
    json!({
        "IcebergSchema": {
            "SchemaFieldList": columns
                .iter()
                .map(|(name, column_type, required)| json!({
                    "Name": name,
                    "Type": column_type,
                    "Required": required,
                }))
                .collect::<Vec<Value>>(),
        }
    })
}

/// The template one row deploys: the table bucket, the namespace in it, one
/// `AWS::S3Tables::Table` per declared table, and an output per published return value so
/// every handle the stack reports is readable.
fn template(row: &Row, tables: &[DeclaredTable]) -> String {
    let mut resources = serde_json::Map::new();
    resources.insert(
        BUCKET.to_string(),
        json!({
            "Type": "AWS::S3Tables::TableBucket",
            "Properties": { "TableBucketName": row.bucket },
        }),
    );
    resources.insert(
        NAMESPACE.to_string(),
        json!({
            "Type": "AWS::S3Tables::Namespace",
            "Properties": {
                "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                "Namespace": row.namespace,
            },
        }),
    );
    let mut outputs = serde_json::Map::new();
    outputs.insert(
        BUCKET_OUTPUT.to_string(),
        json!({ "Value": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] } }),
    );
    for table in tables {
        let mut properties = serde_json::Map::new();
        properties.insert(
            "TableBucketARN".to_string(),
            json!({ "Fn::GetAtt": [BUCKET, "TableBucketARN"] }),
        );
        properties.insert("Namespace".to_string(), Value::String(row.namespace.into()));
        properties.insert("TableName".to_string(), Value::String(table.name.clone()));
        properties.insert(
            "OpenTableFormat".to_string(),
            Value::String(TABLE_FORMAT.to_string()),
        );
        match &table.columns {
            Some(columns) => {
                properties.insert("IcebergMetadata".to_string(), iceberg_metadata(columns));
            }
            None => {
                properties.insert(
                    "WithoutMetadata".to_string(),
                    Value::String(WITHOUT_METADATA.to_string()),
                );
            }
        }
        if let Some((status, target)) = table.compaction {
            properties.insert(
                "Compaction".to_string(),
                json!({ "Status": status, "TargetFileSizeMB": target }),
            );
        }
        if let Some((status, keep, age)) = table.snapshots {
            properties.insert(
                "SnapshotManagement".to_string(),
                json!({
                    "Status": status,
                    "MinSnapshotsToKeep": keep,
                    "MaxSnapshotAgeHours": age,
                }),
            );
        }
        resources.insert(
            table.logical_id.to_string(),
            json!({
                "Type": "AWS::S3Tables::Table",
                "DependsOn": NAMESPACE,
                "Properties": Value::Object(properties),
            }),
        );
        outputs.insert(
            table.logical_id.to_string(),
            json!({ "Value": { "Ref": table.logical_id } }),
        );
        outputs.insert(
            format!("{}Arn", table.logical_id),
            json!({ "Value": { "Fn::GetAtt": [table.logical_id, "TableARN"] } }),
        );
        outputs.insert(
            format!("{}Token", table.logical_id),
            json!({ "Value": { "Fn::GetAtt": [table.logical_id, "VersionToken"] } }),
        );
        outputs.insert(
            format!("{}Warehouse", table.logical_id),
            json!({ "Value": { "Fn::GetAtt": [table.logical_id, "WarehouseLocation"] } }),
        );
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "an S3 Tables estate: a table bucket, a namespace and the tables in it",
        "Resources": Value::Object(resources),
        "Outputs": Value::Object(outputs),
    })
    .to_string()
}

/// Poll `DescribeStacks` until the stack SETTLES, and answer the terminal status it settled
/// at beside the answer it was read from — which is how a client waits for a stack.
async fn settled_stack(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack_name: &str,
) -> (String, String) {
    let deadline = Instant::now() + TERMINAL_WAIT;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks on {stack_name:?}, got \
             {status} with body {described}"
        );
        let reached = opt_element(&described, "StackStatus").unwrap_or_default();
        if TERMINAL_STATUSES.contains(&reached.as_str()) {
            return (reached, described);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stack_name:?} to settle at a terminal status within \
             {TERMINAL_WAIT:?}, it is still {reached:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The physical id each logical resource of a settled stack reports.
async fn reported_ids(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack_name: &str,
) -> BTreeMap<String, String> {
    let (status, resources) = cloudformation(
        router,
        region,
        "DescribeStackResources",
        &[("StackName", stack_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with body \
         {resources}"
    );
    physical_ids_of(&resources)
}

/// `GetTable` on the triple that locates one table — the read a client holding the bucket,
/// the namespace and the name makes (`GET /get-table`, whose members are query parameters).
async fn get_table_by_place(
    router: &MultiServiceRouter,
    region: &str,
    table_bucket_arn: &str,
    namespace: &str,
    name: &str,
) -> (u16, Value) {
    s3tables(
        router,
        region,
        "GET",
        &format!(
            "/get-table?tableBucketARN={}&namespace={}&name={}",
            label(table_bucket_arn),
            label(namespace),
            label(name)
        ),
        None,
    )
    .await
}

/// `GetTable` on a table's own ARN — the read a client holding only the handle the stack
/// exported makes.
async fn get_table_by_arn(
    router: &MultiServiceRouter,
    region: &str,
    table_arn: &str,
) -> (u16, Value) {
    s3tables(
        router,
        region,
        "GET",
        &format!("/get-table?tableArn={}", label(table_arn)),
        None,
    )
    .await
}

/// `ListTables` on a table bucket's ARN (`GET /tables/{tableBucketARN}`).
async fn list_tables(
    router: &MultiServiceRouter,
    region: &str,
    table_bucket_arn: &str,
) -> (u16, Value) {
    s3tables(
        router,
        region,
        "GET",
        &format!("/tables/{}", label(table_bucket_arn)),
        None,
    )
    .await
}

/// `GetTableMaintenanceConfiguration` on the triple that locates one table
/// (`GET /tables/{tableBucketARN}/{namespace}/{name}/maintenance`).
async fn get_table_maintenance(
    router: &MultiServiceRouter,
    region: &str,
    table_bucket_arn: &str,
    namespace: &str,
    name: &str,
) -> (u16, Value) {
    s3tables(
        router,
        region,
        "GET",
        &format!(
            "/tables/{}/{}/{}/maintenance",
            label(table_bucket_arn),
            label(namespace),
            label(name)
        ),
        None,
    )
    .await
}

/// The `(name, tableARN)` pairs one `ListTables` answer reports, sorted so a row compares
/// against the set it declared.
fn listed_tables(answered: &Value) -> Vec<(String, String)> {
    let mut listed: Vec<(String, String)> = answered
        .get("tables")
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries
                .iter()
                .filter_map(|summary| {
                    Some((
                        summary.get("name")?.as_str()?.to_string(),
                        summary.get("tableARN")?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    listed.sort();
    listed
}

/// The single name a `namespace` member carries, which is how the reads of a table answer the
/// namespace holding it (`NamespaceList`).
fn answered_namespace(answered: &Value) -> Option<String> {
    answered
        .get("namespace")
        .and_then(Value::as_array)
        .and_then(|names| match names.as_slice() {
            [only] => only.as_str().map(str::to_string),
            _ => None,
        })
}

/// One member of an answer as text, for the assertions that compare what two reads say.
fn text_member(answered: &Value, member: &str) -> String {
    answered
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The table id one table ARN carries: the `table/<id>` segment Amazon S3 Tables mints, which
/// is what makes the ARN a value no naming rule could have computed.
fn table_id_of(table_arn: &str, table_bucket_arn: &str) -> Option<String> {
    table_arn
        .strip_prefix(&format!("{table_bucket_arn}/table/"))
        .filter(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "-_".contains(character))
        })
        .map(str::to_string)
}

/// Every row: the tables a stack declares exist in Amazon S3 Tables under the bucket and the
/// namespace the declaration named — readable by place and by the ARN the stack exported,
/// listed under that bucket, carrying the metadata and the maintenance the template asked for
/// — and deleting the stack removes them there.
#[tokio::test]
async fn a_declared_table_is_created_in_s3tables_under_its_declared_namespace() {
    let router = build_router();

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let tables = (row.tables)();
        let stack_name = format!("s3tables-tables-{index}");
        let body = template(row, &tables);
        let (status, created) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", stack_name.as_str()),
                ("TemplateBody", body.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {created}"
        );

        let (reached, described) = settled_stack(&router, case, region, &stack_name).await;
        assert_eq!(
            reached, "CREATE_COMPLETE",
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {reached:?} in \
             {described}"
        );

        let arn = table_bucket_arn(region, row.bucket);
        let outputs = outputs_of(&described);
        assert_eq!(
            outputs.get(BUCKET_OUTPUT),
            Some(&arn),
            "case {case:?}: expected output {BUCKET_OUTPUT:?} to be the table bucket ARN \
             {arn:?}, got {:?}",
            outputs.get(BUCKET_OUTPUT)
        );
        let reported = reported_ids(&router, case, region, &stack_name).await;

        for table in &tables {
            let logical_id = table.logical_id;
            let name = table.name.as_str();

            // The read a client that deployed the estate makes: the table is THERE, under the
            // bucket and the namespace the declaration named.
            let (status, record) =
                get_table_by_place(&router, region, &arn, row.namespace, name).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetTable on the declared table \
                 {name:?}, got {status} with body {record}"
            );
            assert_eq!(
                record.get("name").and_then(Value::as_str),
                Some(name),
                "case {case:?}: expected GetTable to report the table name {name:?}, got \
                 {record}"
            );
            assert_eq!(
                answered_namespace(&record).as_deref(),
                Some(row.namespace),
                "case {case:?}: expected GetTable to report the namespace \
                 {:?}, got {record}",
                row.namespace
            );
            assert_eq!(
                record.get("format").and_then(Value::as_str),
                Some(TABLE_FORMAT),
                "case {case:?}: expected GetTable to report the declared format \
                 {TABLE_FORMAT:?}, got {record}"
            );

            // And every handle the stack publishes for it is the one that service answered:
            // the ARN it minted, the version token and the warehouse location it reports.
            let table_arn = text_member(&record, "tableARN");
            let table_id = table_id_of(&table_arn, &arn).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a table ARN under {arn:?} carrying a minted id, \
                     got {table_arn:?}"
                )
            });
            assert_eq!(
                reported.get(logical_id),
                Some(&table_arn),
                "case {case:?}: expected the physical id of {logical_id:?} to be the ARN S3 \
                 Tables minted ({table_arn:?}), got {:?}",
                reported.get(logical_id)
            );
            assert_eq!(
                outputs.get(logical_id),
                Some(&table_arn),
                "case {case:?}: expected output {logical_id:?} to be {table_arn:?}, got {:?}",
                outputs.get(logical_id)
            );
            let arn_output = format!("{logical_id}Arn");
            assert_eq!(
                outputs.get(&arn_output),
                Some(&table_arn),
                "case {case:?}: expected output {arn_output:?} to be {table_arn:?}, got {:?}",
                outputs.get(&arn_output)
            );
            let token_output = format!("{logical_id}Token");
            let version_token = text_member(&record, "versionToken");
            assert!(
                !version_token.is_empty(),
                "case {case:?}: expected GetTable to report a version token, got {record}"
            );
            assert_eq!(
                outputs.get(&token_output),
                Some(&version_token),
                "case {case:?}: expected output {token_output:?} to be the version token S3 \
                 Tables reports ({version_token:?}), got {:?}",
                outputs.get(&token_output)
            );
            let warehouse_output = format!("{logical_id}Warehouse");
            let warehouse = text_member(&record, "warehouseLocation");
            assert!(
                warehouse.contains(&table_id),
                "case {case:?}: expected the warehouse location to be the one S3 Tables \
                 reports for the table {table_id:?}, got {warehouse:?}"
            );
            assert_eq!(
                outputs.get(&warehouse_output),
                Some(&warehouse),
                "case {case:?}: expected output {warehouse_output:?} to be {warehouse:?}, got \
                 {:?}",
                outputs.get(&warehouse_output)
            );

            // The exported ARN is a handle that service resolves on its own.
            let (status, by_arn) = get_table_by_arn(&router, region, &table_arn).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetTable on the ARN the stack exported \
                 ({table_arn:?}), got {status} with body {by_arn}"
            );
            assert_eq!(
                by_arn.get("name").and_then(Value::as_str),
                Some(name),
                "case {case:?}: expected the exported ARN to resolve to {name:?}, got {by_arn}"
            );

            // A table declared WITH an Iceberg schema was created from it, which is the
            // metadata file that create wrote; one declared without metadata has none.
            let metadata_location = record.get("metadataLocation").and_then(Value::as_str);
            match &table.columns {
                Some(_) => assert!(
                    metadata_location.is_some_and(|location| !location.is_empty()),
                    "case {case:?}: expected the declared metadata of {name:?} to have been \
                     written, got {record}"
                ),
                None => assert!(
                    metadata_location.is_none(),
                    "case {case:?}: expected no metadata file for the table {name:?} declared \
                     without any, got {record}"
                ),
            }

            // And each maintenance task the declaration states is the one that service holds
            // for the table.
            if table.compaction.is_some() || table.snapshots.is_some() {
                let (status, maintenance) =
                    get_table_maintenance(&router, region, &arn, row.namespace, name).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200 from \
                     GetTableMaintenanceConfiguration on {name:?}, got {status} with body \
                     {maintenance}"
                );
                if let Some((status_declared, target)) = table.compaction {
                    let held = maintenance
                        .get("configuration")
                        .and_then(|configuration| configuration.get(ICEBERG_COMPACTION))
                        .cloned()
                        .unwrap_or(Value::Null);
                    assert_eq!(
                        held.get("status").and_then(Value::as_str),
                        Some(status_declared.to_ascii_lowercase().as_str()),
                        "case {case:?}: expected the compaction status the declaration stated \
                         ({status_declared:?}), got {held}"
                    );
                    assert_eq!(
                        held.get("settings")
                            .and_then(|settings| settings.get(ICEBERG_COMPACTION))
                            .and_then(|settings| settings.get("targetFileSizeMB"))
                            .and_then(Value::as_u64),
                        Some(target),
                        "case {case:?}: expected the declared target file size {target}, got \
                         {held}"
                    );
                }
                if let Some((status_declared, keep, age)) = table.snapshots {
                    let held = maintenance
                        .get("configuration")
                        .and_then(|configuration| {
                            configuration.get(ICEBERG_SNAPSHOT_MANAGEMENT)
                        })
                        .cloned()
                        .unwrap_or(Value::Null);
                    assert_eq!(
                        held.get("status").and_then(Value::as_str),
                        Some(status_declared.to_ascii_lowercase().as_str()),
                        "case {case:?}: expected the snapshot management status the \
                         declaration stated ({status_declared:?}), got {held}"
                    );
                    let settings = held
                        .get("settings")
                        .and_then(|settings| settings.get(ICEBERG_SNAPSHOT_MANAGEMENT))
                        .cloned()
                        .unwrap_or(Value::Null);
                    assert_eq!(
                        settings.get("minSnapshotsToKeep").and_then(Value::as_u64),
                        Some(keep),
                        "case {case:?}: expected the declared minimum of {keep} snapshots, got \
                         {settings}"
                    );
                    assert_eq!(
                        settings.get("maxSnapshotAgeHours").and_then(Value::as_u64),
                        Some(age),
                        "case {case:?}: expected the declared maximum snapshot age of {age} \
                         hours, got {settings}"
                    );
                }
            }
        }

        // Amazon S3 Tables lists exactly the declared tables under that bucket, each under
        // the ARN the stack exported for it.
        let (status, listed) = list_tables(&router, region, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListTables on the ARN the stack published, \
             got {status} with body {listed}"
        );
        let mut declared: Vec<(String, String)> = tables
            .iter()
            .map(|table| {
                (
                    table.name.clone(),
                    outputs
                        .get(&format!("{}Arn", table.logical_id))
                        .cloned()
                        .unwrap_or_default(),
                )
            })
            .collect();
        declared.sort();
        let found = listed_tables(&listed);
        assert_eq!(
            found, declared,
            "case {case:?}: expected ListTables to report the declared tables under the ARNs \
             the stack exported {declared:?}, got {found:?} in {listed}"
        );

        // Deleting the stack removes what it created in that service, tables included.
        let (status, deleted) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", &stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
        );
        for table in &tables {
            let deadline = Instant::now() + TERMINAL_WAIT;
            loop {
                let (status, answered) =
                    get_table_by_place(&router, region, &arn, row.namespace, &table.name).await;
                if status == 404 {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: expected the table {:?} to be gone from S3 Tables within \
                     {TERMINAL_WAIT:?} of the stack's deletion, GetTable answers {status} with \
                     body {answered}",
                    table.name
                );
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }
}

/// What one refusal row declares that no table can be created for: each a different way a
/// declaration leaves what the deployment will carry to Amazon S3 Tables.
#[derive(Clone, Debug)]
enum Refused {
    /// A `TableName` outside the published form (`TableName`: pattern `^[0-9a-z_]*$`, 1 to 255
    /// characters), which that service itself refuses.
    Name(String),
    /// A compaction target file size outside the bounds that service publishes for one.
    TargetFileSize(u64),
    /// Both ways of stating a table's metadata at once, which state the same thing twice.
    MetadataAndWithout,
    /// A `WithoutMetadata` value the property does not admit.
    WithoutMetadataValue(&'static str),
}

impl Refused {
    /// The `TableName` the row declares, which is a name the owning service accepts for every
    /// row whose subject is something else.
    fn name(&self) -> String {
        match self {
            Self::Name(name) => name.clone(),
            Self::TargetFileSize(_) => "compacted".to_string(),
            Self::MetadataAndWithout => "both_ways".to_string(),
            Self::WithoutMetadataValue(_) => "no_metadata".to_string(),
        }
    }

    /// The `Properties` the row's table is declared with.
    fn properties(&self, namespace: &str) -> Value {
        let mut properties = json!({
            "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
            "Namespace": namespace,
            "TableName": self.name(),
            "OpenTableFormat": TABLE_FORMAT,
        });
        let members = properties.as_object_mut().expect("a property object");
        match self {
            Self::Name(_) => {
                members.insert(
                    "WithoutMetadata".to_string(),
                    Value::String(WITHOUT_METADATA.to_string()),
                );
            }
            Self::TargetFileSize(target) => {
                members.insert(
                    "WithoutMetadata".to_string(),
                    Value::String(WITHOUT_METADATA.to_string()),
                );
                members.insert(
                    "Compaction".to_string(),
                    json!({ "Status": "enabled", "TargetFileSizeMB": target }),
                );
            }
            Self::MetadataAndWithout => {
                members.insert(
                    "WithoutMetadata".to_string(),
                    Value::String(WITHOUT_METADATA.to_string()),
                );
                members.insert(
                    "IcebergMetadata".to_string(),
                    iceberg_metadata(&[("id", "long", true)]),
                );
            }
            Self::WithoutMetadataValue(stated) => {
                members.insert(
                    "WithoutMetadata".to_string(),
                    Value::String((*stated).to_string()),
                );
            }
        }
        properties
    }
}

/// A stack whose template declares a table that cannot be created does not report a resource
/// nothing created: the stack fails naming that resource, and no table of that name exists in
/// the namespace.
///
/// The rows are the ways a declaration leaves what the deployment will carry to that service:
/// a name outside the published form in each of the three ways one can be, a compaction target
/// file size one MB under the published minimum, a declaration that states the table's
/// metadata both ways at once, and one whose `WithoutMetadata` is a value the property does not
/// admit.
#[tokio::test]
async fn a_table_the_owning_service_refuses_fails_the_stack() {
    let router = build_router();
    let region = "us-east-2";
    let refused = "DeclaredTable";

    for (index, (case, declared)) in [
        (
            "an upper-case table name",
            Refused::Name("Orders".to_string()),
        ),
        (
            "a table name carrying a character the published set excludes",
            Refused::Name("raw-events".to_string()),
        ),
        (
            "a table name one character past the published maximum",
            Refused::Name(table_name_of(TABLE_NAME_MAX + 1)),
        ),
        (
            "a compaction target file size one MB under the published minimum",
            Refused::TargetFileSize(TARGET_FILE_SIZE_MIN_MB - 1),
        ),
        (
            "a declaration stating the table's metadata both ways at once",
            Refused::MetadataAndWithout,
        ),
        (
            "a WithoutMetadata value the property does not admit",
            Refused::WithoutMetadataValue("No"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let bucket = format!("tbl-refused-{index}");
        let namespace = "refusals";
        let name = declared.name();
        let body = json!({
            "Resources": {
                BUCKET: {
                    "Type": "AWS::S3Tables::TableBucket",
                    "Properties": { "TableBucketName": bucket },
                },
                NAMESPACE: {
                    "Type": "AWS::S3Tables::Namespace",
                    "Properties": {
                        "TableBucketARN": { "Fn::GetAtt": [BUCKET, "TableBucketARN"] },
                        "Namespace": namespace,
                    },
                },
                refused: {
                    "Type": "AWS::S3Tables::Table",
                    "DependsOn": NAMESPACE,
                    "Properties": declared.properties(namespace),
                },
            }
        })
        .to_string();
        let stack_name = format!("s3tables-table-refused-{index}");
        let (status, created) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", stack_name.as_str()),
                ("TemplateBody", body.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack — the template declares a type \
             CloudFormation publishes — got {status} with body {created}"
        );

        let (reached, described) = settled_stack(&router, case, region, &stack_name).await;
        assert!(
            reached.starts_with("CREATE_FAILED") || reached.starts_with("ROLLBACK"),
            "case {case:?}: expected the stack not to report a created table, got {reached:?} \
             in {described}"
        );
        let reason = opt_element(&described, "StackStatusReason").unwrap_or_default();
        assert!(
            reason.contains(refused),
            "case {case:?}: expected the failure to name the resource, got {reason:?}"
        );

        // And nothing exists under the place that declaration named.
        let arn = table_bucket_arn(region, &bucket);
        let (status, answered) = get_table_by_place(&router, region, &arn, namespace, &name).await;
        assert_ne!(
            status, 200,
            "case {case:?}: expected no table named {name:?}, GetTable answered {status} with \
             body {answered}"
        );
    }
}

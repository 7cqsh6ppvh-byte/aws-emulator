// SPDX-License-Identifier: CC0-1.0

//! The KEY TEXTS of the records a VERSIONED `AMAZON_DYNAMODB` data source appends to its delta
//! sync table, over the base tables and the request members that reshape them.
//!
//! The rule these cases assert, one level above the recorded cases (one put naming no
//! `customPartitionKey`, and one naming it with `populateIndexFields`):
//!
//! > A delta record's own partition (`ds_pk`) names the BASE TABLE and the day the change was
//! > made in, and — for a write that shards its log by one attribute of the changed item
//! > (`customPartitionKey`) — the VALUE that item carries for it; its sort key (`ds_sk`) names
//! > the time of day, the rest of that item's key innermost first (the base table's sort key
//! > before its partition key, and nothing at all where the record's partition already carries
//! > the whole key) and the version the change made. A write asking for the index attributes
//! > (`populateIndexFields`) carries the whole day under one index partition (`gsi_ds_pk`) and
//! > the WHOLE key of the changed item as one part of the index's sort key (`gsi_ds_sk`), its
//! > values in the base table's own key schema order joined by `#`.
//!
//! The rows span what the rule generalises over: the base table's key (one attribute, and a
//! partition key with a sort key), which attribute the write shards its log by (the partition
//! key, the sort key, none), and whether it asks for the index attributes (with a shard and
//! without one). Every record is read back out of the delta table through DynamoDB's own reader,
//! and the day and the time of day each text is checked against are the moment the record itself
//! carries — so no assertion rests on the clock the suite ran at.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api::LOOPBACK_HOST;
use crate::event_api_data_plane::appsync;
use crate::graphql_api_dynamodb_conditional_and_delta_log::create_table;
use crate::graphql_api_iam_realtime_dynamodb_flow::{create_role, dynamodb, emulator};
use crate::graphql_api_mapping_template_resolvers::{
    install_schema, post_graphql, GraphqlApi, REGION,
};

/// The two base tables the cases write — one keyed by a single attribute, one by a partition key
/// and a sort key — and the log both data sources append their changes to.
const MEMOS_TABLE: &str = "appsync-delta-memos";
const SLOTS_TABLE: &str = "appsync-delta-slots";
const LOG_TABLE: &str = "appsync-delta-key-log";

/// The attributes each of them is keyed by.
const MEMO_KEY: &str = "memoId";
const SLOT_PARTITION_KEY: &str = "owner";
const SLOT_SORT_KEY: &str = "slot";
const LOG_PARTITION_KEY: &str = "ds_pk";
const LOG_SORT_KEY: &str = "ds_sk";

/// The attributes a record carries for the index over the log.
const INDEX_PARTITION_KEY: &str = "gsi_ds_pk";
const INDEX_SORT_KEY: &str = "gsi_ds_sk";

/// The two data sources, one per base table, both versioned and both logging to [`LOG_TABLE`].
const MEMOS_SOURCE: &str = "Memos";
const SLOTS_SOURCE: &str = "Slots";

/// "The number of minutes that a Delta Sync log entry is stored in the Delta Sync table"
/// (`DeltaSyncConfig$deltaSyncTableTTL`): long enough that nothing the suite writes is reapable
/// while a case reads it.
const LOG_RETENTION_MINUTES: i64 = 60;

/// The `runtime` the resolvers of this suite are defined under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The schema the API is created with.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
     \n\
     type Memo {\n  memoId: ID!\n  title: String\n  _version: Int\n}\n\
     \n\
     type Slot {\n  owner: ID!\n  slot: String\n  label: String\n  _version: Int\n}\n\
     \n\
     type Query {\n  readMemo(memoId: ID!): Memo\n}\n\
     \n\
     type Mutation {\n  \
     writeMemo(memoId: ID!, title: String!): Memo\n  \
     writeMemoSharded(memoId: ID!, title: String!): Memo\n  \
     writeSlot(owner: ID!, slot: String!, label: String!): Slot\n  \
     writeSlotShardedByOwner(owner: ID!, slot: String!, label: String!): Slot\n  \
     writeSlotShardedBySlot(owner: ID!, slot: String!, label: String!): Slot\n  \
     writeSlotIndexed(owner: ID!, slot: String!, label: String!): Slot\n}\n";

/// RULE: the key texts of a delta record are the base table, the day, the shard the write names
/// and the rest of the changed item's key with the version it made.
#[tokio::test]
async fn a_delta_records_key_texts_name_the_table_the_day_the_shard_and_the_item() {
    let router = emulator();
    for (table, keyed) in [
        (MEMOS_TABLE, &[(MEMO_KEY, "HASH")][..]),
        (
            SLOTS_TABLE,
            &[(SLOT_PARTITION_KEY, "HASH"), (SLOT_SORT_KEY, "RANGE")][..],
        ),
        (
            LOG_TABLE,
            &[(LOG_PARTITION_KEY, "HASH"), (LOG_SORT_KEY, "RANGE")][..],
        ),
    ] {
        create_table(&router, table, keyed).await;
    }
    let role = create_role(&router, "appsync-delta-key-texts-role", "*").await;
    let api = create_api(&router, &role).await;

    /// One case: what it exercises, the mutation it drives, the item it writes, the base table
    /// that item lives in, and the four key texts the record must carry — each written from the
    /// day (`{day}`) and the time of day (`{time}`) the record itself stamps.
    struct Case<'a> {
        case: &'a str,
        field: &'a str,
        variables: Value,
        table: &'a str,
        partition: &'a str,
        within: &'a str,
        indexed: Option<(&'a str, &'a str)>,
    }
    let cases = [
        Case {
            case: "a one-attribute key, sharded by nothing",
            field: "writeMemo",
            variables: json!({"memoId": "m-plain", "title": "first"}),
            table: MEMOS_TABLE,
            partition: "{day}",
            within: "{time}:m-plain:1",
            indexed: None,
        },
        Case {
            case: "a one-attribute key the write shards by, asking for the index attributes",
            field: "writeMemoSharded",
            variables: json!({"memoId": "m-sharded", "title": "first"}),
            table: MEMOS_TABLE,
            partition: "{day}:m-sharded",
            // The record's own partition carries the whole key, so the sort key names no item.
            within: "{time}:1",
            indexed: Some(("{day}", "{time}:m-sharded:1")),
        },
        Case {
            case: "a composite key, sharded by nothing",
            field: "writeSlot",
            variables: json!({"owner": "o-plain", "slot": "s-plain", "label": "first"}),
            table: SLOTS_TABLE,
            partition: "{day}",
            within: "{time}:s-plain:o-plain:1",
            indexed: None,
        },
        Case {
            case: "a composite key sharded by the base table's partition key, with the index \
                   attributes",
            field: "writeSlotShardedByOwner",
            variables: json!({"owner": "o-owned", "slot": "s-owned", "label": "first"}),
            table: SLOTS_TABLE,
            partition: "{day}:o-owned",
            within: "{time}:s-owned:1",
            indexed: Some(("{day}", "{time}:o-owned#s-owned:1")),
        },
        Case {
            case: "a composite key sharded by the base table's sort key",
            field: "writeSlotShardedBySlot",
            variables: json!({"owner": "o-slotted", "slot": "s-slotted", "label": "first"}),
            table: SLOTS_TABLE,
            partition: "{day}:s-slotted",
            within: "{time}:o-slotted:1",
            indexed: None,
        },
        Case {
            case: "a composite key asking for the index attributes without sharding its log",
            field: "writeSlotIndexed",
            variables: json!({"owner": "o-indexed", "slot": "s-indexed", "label": "first"}),
            table: SLOTS_TABLE,
            partition: "{day}",
            within: "{time}:s-indexed:o-indexed:1",
            indexed: Some(("{day}", "{time}:o-indexed#s-indexed:1")),
        },
    ];
    for case in &cases {
        let what = case.case;
        let written = mutated(&api, what, case.field, &case.variables).await;
        assert_eq!(
            written.get("errors"),
            None,
            "case {what:?}: expected the write to be answered without errors, got {written}"
        );
        let record = logged_record(&router, what, &case.variables).await;
        let (day, time) = stamped_at(what, &record);
        let text = |layout: &str| {
            format!("{}:{}", case.table, layout)
                .replace("{day}", &day)
                .replace("{time}", &time)
        };
        // The sort key is written from the time of day alone, so it carries no table name.
        let within = case.within.replace("{time}", &time);
        assert_eq!(
            record[LOG_PARTITION_KEY]["S"].as_str(),
            Some(text(case.partition).as_str()),
            "case {what:?}: expected the partition {:?}, got {record}",
            text(case.partition)
        );
        assert_eq!(
            record[LOG_SORT_KEY]["S"].as_str(),
            Some(within.as_str()),
            "case {what:?}: expected the sort key {within:?}, got {record}"
        );
        match case.indexed {
            None => assert_eq!(
                (
                    record.get(INDEX_PARTITION_KEY),
                    record.get(INDEX_SORT_KEY),
                ),
                (None, None),
                "case {what:?}: expected no index attributes, got {record}"
            ),
            Some((partition, sort)) => {
                let indexed_within = sort.replace("{time}", &time);
                assert_eq!(
                    (
                        record[INDEX_PARTITION_KEY]["S"].as_str(),
                        record[INDEX_SORT_KEY]["S"].as_str(),
                    ),
                    (
                        Some(text(partition).as_str()),
                        Some(indexed_within.as_str()),
                    ),
                    "case {what:?}: expected the index keys {:?} and {indexed_within:?}, got \
                     {record}",
                    text(partition)
                );
            }
        }
    }
}

/// Drive one mutation of `field` and answer the document the endpoint served.
async fn mutated(api: &GraphqlApi, case: &str, field: &str, variables: &Value) -> Value {
    let document = if field.starts_with("writeMemo") {
        format!(
            "mutation M($memoId: ID!, $title: String!) \
             {{ {field}(memoId: $memoId, title: $title) {{ memoId title _version }} }}"
        )
    } else {
        format!(
            "mutation M($owner: ID!, $slot: String!, $label: String!) \
             {{ {field}(owner: $owner, slot: $slot, label: $label) \
             {{ owner slot label _version }} }}"
        )
    };
    let (status, body) = post_graphql(
        case,
        api,
        &json!({"query": document, "variables": variables.clone()}),
        &[("x-api-key", api.api_key.as_str())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {body}"
    );
    body
}

/// The ONE record the log holds for the item `variables` addresses, read through DynamoDB's own
/// reader: a record carries the row the change left, so the record of one item is the one whose
/// own attributes hold that item's key values.
async fn logged_record(router: &MultiServiceRouter, case: &str, variables: &Value) -> Value {
    let read = dynamodb(
        router,
        "Scan",
        json!({"TableName": LOG_TABLE, "ConsistentRead": true}),
    )
    .await;
    let addressed: Vec<(&str, &str)> = [MEMO_KEY, SLOT_PARTITION_KEY, SLOT_SORT_KEY]
        .into_iter()
        .filter_map(|attribute| {
            variables
                .get(attribute)
                .and_then(Value::as_str)
                .map(|value| (attribute, value))
        })
        .collect();
    let held: Vec<Value> = read["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|record| {
            addressed
                .iter()
                .all(|(attribute, value)| record[*attribute]["S"].as_str() == Some(*value))
        })
        .collect();
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected one record per change, got {held:?}"
    );
    held.into_iter().next().unwrap_or(Value::Null)
}

/// The day and the time of day one record's keys are written from: the moment of the change the
/// record logs, which the record carries itself.
fn stamped_at(case: &str, record: &Value) -> (String, String) {
    let changed_at: i64 = record["_lastChangedAt"]["N"]
        .as_str()
        .and_then(|at| at.parse().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: a record carries the moment of its change, got {record}")
        });
    let at = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(changed_at)
        .unwrap_or_else(|| panic!("case {case:?}: expected a point in time, got {changed_at}"));
    (
        at.format("%Y-%m-%d").to_string(),
        at.format("%H:%M:%S%.3f").to_string(),
    )
}

/// Create the `API_KEY` API with [`SCHEMA`], the two versioned data sources and one APPSYNC_JS
/// resolver per field.
async fn create_api(router: &MultiServiceRouter, role_arn: &str) -> GraphqlApi {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": "delta-key-texts", "authenticationType": "API_KEY"})),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = crate::graphql_api_endpoint_dns_records::published_authority(api, "GRAPHQL");
    assert!(
        graphql.starts_with(&format!("{LOOPBACK_HOST}:")),
        "uris.GRAPHQL must be published on an address this emulator serves, got {graphql:?}"
    );
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, SCHEMA).await;
    for (source, table) in [(MEMOS_SOURCE, MEMOS_TABLE), (SLOTS_SOURCE, SLOTS_TABLE)] {
        let (status, answered) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/datasources"),
            Some(json!({
                "name": source,
                "type": "AMAZON_DYNAMODB",
                "serviceRoleArn": role_arn,
                "dynamodbConfig": {
                    "tableName": table,
                    "awsRegion": REGION,
                    "versioned": true,
                    "deltaSyncConfig": {
                        "baseTableTTL": 0,
                        "deltaSyncTableName": LOG_TABLE,
                        "deltaSyncTableTTL": LOG_RETENTION_MINUTES,
                    },
                },
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateDataSource({source}) must answer 200, got {answered}"
        );
    }
    for (field, source, request_handler) in RESOLVERS {
        let (status, resolver) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": source,
                "code": format!("{request_handler}\n{RESPONSE_HANDLER}"),
                "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
                "syncConfig": {
                    "conflictDetection": "VERSION",
                    "conflictHandler": "OPTIMISTIC_CONCURRENCY",
                },
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for Mutation.{field} must answer 200, got {resolver}"
        );
    }
    GraphqlApi {
        api_id,
        graphql,
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// The response handler every resolver of this suite shares.
const RESPONSE_HANDLER: &str = "export function response(ctx) {\n  \
                                if (ctx.error) {\n    \
                                util.error(ctx.error.message, ctx.error.type);\n  }\n  \
                                return ctx.result;\n}\n";

/// Every resolver of this suite: the field it is defined on, the data source it writes through,
/// and the request handler it is defined by — where the write states the attribute it shards its
/// log by and whether it asks for the index attributes.
const RESOLVERS: &[(&str, &str, &str)] = &[
    (
        "writeMemo",
        MEMOS_SOURCE,
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {memoId: ctx.args.memoId},\n    \
         item: {title: ctx.args.title},\n  \
         });\n}\n",
    ),
    (
        "writeMemoSharded",
        MEMOS_SOURCE,
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {memoId: ctx.args.memoId},\n    \
         item: {title: ctx.args.title},\n    \
         customPartitionKey: 'memoId',\n    \
         populateIndexFields: true,\n  \
         });\n}\n",
    ),
    (
        "writeSlot",
        SLOTS_SOURCE,
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {owner: ctx.args.owner, slot: ctx.args.slot},\n    \
         item: {label: ctx.args.label},\n  \
         });\n}\n",
    ),
    (
        "writeSlotShardedByOwner",
        SLOTS_SOURCE,
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {owner: ctx.args.owner, slot: ctx.args.slot},\n    \
         item: {label: ctx.args.label},\n    \
         customPartitionKey: 'owner',\n    \
         populateIndexFields: true,\n  \
         });\n}\n",
    ),
    (
        "writeSlotShardedBySlot",
        SLOTS_SOURCE,
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {owner: ctx.args.owner, slot: ctx.args.slot},\n    \
         item: {label: ctx.args.label},\n    \
         customPartitionKey: 'slot',\n  \
         });\n}\n",
    ),
    (
        "writeSlotIndexed",
        SLOTS_SOURCE,
        "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
         \n\
         export function request(ctx) {\n  \
         return ddb.put({\n    \
         key: {owner: ctx.args.owner, slot: ctx.args.slot},\n    \
         item: {label: ctx.args.label},\n    \
         populateIndexFields: true,\n  \
         });\n}\n",
    ),
];

// SPDX-License-Identifier: CC0-1.0

//! WHEN a request's own facts are settled: before the resource it addresses is resolved.
//!
//! RULE: DynamoDB settles what a request STATES before it looks up the resource that request
//! addresses, so a request no state could satisfy is refused as the malformed request it is —
//! `ValidationException`, HTTP 400, with the sentence for the member it got wrong — whether or
//! not the table, the index or the replication group it named is there. The class a client
//! branches on therefore follows the defect and never the store: a missing resource is
//! reported only for a request that is otherwise serviceable.
//!
//! Two surfaces state criteria a request alone decides, and the rows below drive both:
//!
//! * a filtered export's `FilterSpecification` — each entry of its expression attribute map
//!   maps a token an expression writes to what that token stands for, and the entry is bounded
//!   by the length a substitution token may carry, so an entry past it is refused before the
//!   `TableArn` is resolved (where the emulator answered `TableNotFoundException`);
//! * an auto scaling settings update — "the scaling policy to apply for scaling target global
//!   table or global secondary index capacity units"
//!   (`AutoScalingSettingsUpdate$ScalingPolicyUpdate`) is what steers the capacity, so an
//!   update that states no policy while not disabling auto scaling is refused before the
//!   global table is resolved (where the emulator answered `ResourceNotFoundException`).
//!
//! The rows span what each rule generalises over: for the export, WHICH half of the entry is
//! too long and which of the two tables carried it, and HOW far past the bound it is (one
//! byte, one byte in two-byte characters, far past it, and past the bound the MODEL declares
//! on an attribute name, which the validating walk words itself), driven over a table that
//! exists and a table that does not; for the auto scaling update, WHICH member of the request
//! carried the settings update (the group's write capacity, an index's, a replica's read
//! capacity, a replica index's) and what it stated instead of a policy, driven over a global
//! table, a table that is no global table and a name no table answers to. Each rule's own
//! bound is driven too: an entry at the length a token may carry, and an update that disables
//! auto scaling, are both served past the validation stage.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{call_in, emulator, error_code, message, ok_in, table_when, REGION};

/// The longest an ENTRY of the expression attribute map may be, in bytes: the documented limit
/// on a substitution token, counted over the whole key the request sent — the member's prefix
/// character included (`state::MAX_SUBSTITUTION_KEY_BYTES`) — and over the attribute name a
/// names entry maps its token to.
const MAX_SUBSTITUTION_KEY_BYTES: usize = 255;

/// The longest an attribute NAME may be, in bytes: the bound the model declares on the shape
/// every member carrying one targets (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#AttributeName")` gives `@length` 0..65535), which the
/// validating walk reports against before this surface's own bound is reached.
const MAX_ATTRIBUTE_NAME_BYTES: usize = 65535;

/// AWS's sentence for an expression attribute map entry past the bound on the EXPORT surface:
/// the opening this surface states its own request refusals under, then the defect, with no
/// variable part — it names neither the map the entry sat in, nor which half of it was too
/// long, nor its size. Spelled out here rather than called, so a change to the wording fails
/// this suite instead of passing with it.
const KEY_TOO_LONG: &str =
    "Invalid Request: The expression attribute map contains a key that is too long";

/// AWS's sentence for an auto scaling settings update that states no scaling policy: the
/// failure to update the addressed global table's settings, naming the table between the
/// single typographic quotation marks AWS states this sentence with, and then the defect.
fn policy_required(name: &str) -> String {
    format!(
        "Failed to update settings for global table with name: \u{2018}{name}\u{2019}: \
         Parameters 'ScalingPolicyUpdate' are required unless auto scaling is being disabled."
    )
}

/// The table the export rows address, and a name no table answers to.
const EXPORTED_TABLE: &str = "RequestFacts.Exported";
const ABSENT_TABLE: &str = "RequestFacts.Absent";

/// The destination every export row names. No row starts an export, so nothing is ever
/// written to it.
const BUCKET: &str = "request-facts-before-lookup";

/// The global secondary index the auto scaling rows scale.
const INDEX: &str = "ByStatus";

/// A substitution key of `bytes` bytes under `prefix`, spelled over the alphabet every
/// expression grammar of this service reads a token's name in.
fn key_of(prefix: char, bytes: usize) -> String {
    format!("{prefix}{}", "a".repeat(bytes - prefix.len_utf8()))
}

/// One `FilterSpecification` whose NAMES table defines `key`, referenced by a filter so the
/// token the request defines is one an expression uses.
fn names_filter(key: &str) -> Value {
    json!({
        "FilterExpression": format!("{key} = :colour"),
        "ExpressionAttributeNames": {key: "Colour"},
        "ExpressionAttributeValues": {":colour": {"S": "red"}},
    })
}

/// One `FilterSpecification` whose VALUES table defines `key`, referenced the same way.
fn values_filter(key: &str) -> Value {
    json!({
        "FilterExpression": format!("Colour = {key}"),
        "ExpressionAttributeValues": {key: {"S": "red"}},
    })
}

/// One `FilterSpecification` whose NAMES table maps a short token to `name`, referenced by a
/// filter so the token the request defines is one an expression uses.
fn named_attribute_filter(name: &str) -> Value {
    json!({
        "FilterExpression": "#named = :colour",
        "ExpressionAttributeNames": {"#named": name},
        "ExpressionAttributeValues": {":colour": {"S": "red"}},
    })
}

/// One row of the export table: the criteria, and the whole message they earn — or `None` for
/// criteria that pass this stage, which the state of the table they addressed then answers.
struct FilterRow {
    case: &'static str,
    filter: Value,
    refusal: Option<String>,
}

fn filter_rows() -> Vec<FilterRow> {
    let entry_too_long = || Some(KEY_TOO_LONG.to_string());
    let name_too_large = || {
        Some(format!(
            "Attribute name is too large, must be less than {} bytes for key #named",
            MAX_ATTRIBUTE_NAME_BYTES + 1
        ))
    };
    vec![
        FilterRow {
            case: "a names-table key one byte past the bound",
            filter: names_filter(&key_of('#', MAX_SUBSTITUTION_KEY_BYTES + 1)),
            refusal: entry_too_long(),
        },
        FilterRow {
            case: "a values-table key one byte past the bound",
            filter: values_filter(&key_of(':', MAX_SUBSTITUTION_KEY_BYTES + 1)),
            refusal: entry_too_long(),
        },
        FilterRow {
            case: "a names-table key far past the bound",
            filter: names_filter(&key_of('#', 4 * (MAX_SUBSTITUTION_KEY_BYTES + 1))),
            refusal: entry_too_long(),
        },
        FilterRow {
            case: "a values-table key far past the bound",
            filter: values_filter(&key_of(':', 4 * (MAX_SUBSTITUTION_KEY_BYTES + 1))),
            refusal: entry_too_long(),
        },
        FilterRow {
            case: "a names-table value one byte past the bound",
            filter: named_attribute_filter(&"n".repeat(MAX_SUBSTITUTION_KEY_BYTES + 1)),
            refusal: entry_too_long(),
        },
        FilterRow {
            case: "a names-table value one byte past the bound in two-byte characters",
            // 'é' is two bytes in UTF-8, so half as many characters reach the same byte count.
            filter: named_attribute_filter(&"é".repeat(MAX_SUBSTITUTION_KEY_BYTES / 2 + 1)),
            refusal: entry_too_long(),
        },
        FilterRow {
            case: "a names-table value far past the bound",
            filter: named_attribute_filter(&"n".repeat(4 * (MAX_SUBSTITUTION_KEY_BYTES + 1))),
            refusal: entry_too_long(),
        },
        FilterRow {
            // Past the bound the MODEL declares on an attribute name, which the validating
            // walk reports in its own sentence before this surface's bound is reached.
            case: "a names-table value past the attribute-name bound",
            filter: named_attribute_filter(&"n".repeat(MAX_ATTRIBUTE_NAME_BYTES + 1)),
            refusal: name_too_large(),
        },
        FilterRow {
            case: "a names-table key at the bound",
            filter: names_filter(&key_of('#', MAX_SUBSTITUTION_KEY_BYTES)),
            refusal: None,
        },
        FilterRow {
            case: "a names-table value at the bound",
            filter: named_attribute_filter(&"n".repeat(MAX_SUBSTITUTION_KEY_BYTES)),
            refusal: None,
        },
        FilterRow {
            case: "a values-table key at the bound",
            filter: values_filter(&key_of(':', MAX_SUBSTITUTION_KEY_BYTES)),
            refusal: None,
        },
    ]
}

/// The head of a message: a refusal that echoed a key of this size back is no text to print
/// whole.
fn head_of(text: &str) -> String {
    let head: String = text.chars().take(200).collect();
    if head.len() < text.len() {
        format!("{head}… [{} bytes]", text.len())
    } else {
        head
    }
}

/// The provisioned table the rows address, created in [`REGION`] with one global secondary
/// index — the capacities an auto scaling policy steers are provisioned ones.
async fn create_table(router: &MultiServiceRouter, name: &str) {
    ok_in(
        router,
        REGION,
        "CreateTable",
        json!({
            "TableName": name,
            "KeySchema": [{"AttributeName": "Id", "KeyType": "HASH"}],
            "AttributeDefinitions": [
                {"AttributeName": "Id", "AttributeType": "S"},
                {"AttributeName": "Status", "AttributeType": "S"},
            ],
            "BillingMode": "PROVISIONED",
            "ProvisionedThroughput": {"ReadCapacityUnits": 5, "WriteCapacityUnits": 5},
            "GlobalSecondaryIndexes": [{
                "IndexName": INDEX,
                "KeySchema": [{"AttributeName": "Status", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "ALL"},
                "ProvisionedThroughput": {"ReadCapacityUnits": 5, "WriteCapacityUnits": 5},
            }],
        }),
    )
    .await;
    table_when(router, name, REGION, name, |table| {
        table["TableStatus"] == json!("ACTIVE")
    })
    .await;
}

#[tokio::test]
async fn an_over_long_filter_map_entry_is_refused_before_the_exported_table_is_resolved() {
    let router = emulator();
    create_table(&router, EXPORTED_TABLE).await;

    // Each row is driven over a table this store HOLDS and over a name it holds nothing
    // under: the refusal about the criteria is the same either way, because the criteria are
    // settled before the ARN is resolved. A row inside the bound passes that stage, so what
    // answers it is the state of the table it addressed — the miss this operation models for
    // a table that is not there, and the precondition for the table that is.
    for (table, missing) in [(EXPORTED_TABLE, false), (ABSENT_TABLE, true)] {
        for (at, row) in filter_rows().into_iter().enumerate() {
            let case = format!("{}: addressing {table}", row.case);
            let (status, body) = call_in(
                &router,
                REGION,
                "ExportTableToPointInTime",
                json!({
                    "TableArn": state::table_arn(REGION, table),
                    "S3Bucket": BUCKET,
                    "ClientToken": format!("request-facts-{table}-{at}"),
                    "FilterSpecification": row.filter,
                }),
            )
            .await;
            let expected = match &row.refusal {
                Some(stated) => ("ValidationException", stated.clone()),
                None if missing => (
                    "TableNotFoundException",
                    format!("Table not found: {}", state::table_arn(REGION, table)),
                ),
                None => (
                    "PointInTimeRecoveryUnavailableException",
                    format!("Point in time recovery is not enabled for table '{table}'"),
                ),
            };
            assert_eq!(
                (status, error_code(&body), head_of(&message(&body))),
                (400, expected.0.to_string(), head_of(&expected.1)),
                "case {case:?}: expected 400 {} with {:?}, got {status} with {:?} {:?}",
                expected.0,
                head_of(&expected.1),
                error_code(&body),
                head_of(&message(&body))
            );
        }
    }

    // No row started an export: the refusals and the preconditions recorded nothing.
    let listed = ok_in(&router, REGION, "ListExports", json!({})).await;
    assert_eq!(
        listed["ExportSummaries"],
        json!([]),
        "case \"the rows recorded nothing\": expected an empty catalogue, got {listed}"
    );
}

/// The window every settings update below states, which is no substitute for the policy that
/// steers the capacity between its bounds.
fn window() -> Value {
    json!({"MinimumUnits": 1, "MaximumUnits": 10})
}

/// The same window, with the policy a settings update has to state beside it.
fn window_with_policy() -> Value {
    json!({
        "MinimumUnits": 1,
        "MaximumUnits": 10,
        "ScalingPolicyUpdate": {
            "PolicyName": "steers-the-capacity",
            "TargetTrackingScalingPolicyConfiguration": {"TargetValue": 70.0},
        },
    })
}

/// One row of the auto scaling table: the members the request states its update through, and
/// whether that update states the policy (or asks for the scaling to be turned off).
struct UpdateRow {
    case: &'static str,
    /// The request's members beside `TableName`, built over the Region the replica rows name.
    members: Value,
    refused: bool,
}

fn update_rows() -> Vec<UpdateRow> {
    vec![
        UpdateRow {
            case: "the group's write capacity, with no policy",
            members: json!({"ProvisionedWriteCapacityAutoScalingUpdate": window()}),
            refused: true,
        },
        UpdateRow {
            case: "an index's write capacity, with no policy",
            members: json!({
                "GlobalSecondaryIndexUpdates": [{
                    "IndexName": INDEX,
                    "ProvisionedWriteCapacityAutoScalingUpdate": window(),
                }],
            }),
            refused: true,
        },
        UpdateRow {
            case: "a replica's read capacity, with no policy",
            members: json!({
                "ReplicaUpdates": [{
                    "RegionName": REGION,
                    "ReplicaProvisionedReadCapacityAutoScalingUpdate": window(),
                }],
            }),
            refused: true,
        },
        UpdateRow {
            case: "a replica index's read capacity, with no policy",
            members: json!({
                "ReplicaUpdates": [{
                    "RegionName": REGION,
                    "ReplicaGlobalSecondaryIndexUpdates": [{
                        "IndexName": INDEX,
                        "ProvisionedReadCapacityAutoScalingUpdate": window(),
                    }],
                }],
            }),
            refused: true,
        },
        UpdateRow {
            case: "one update of several stating no policy",
            members: json!({
                "ProvisionedWriteCapacityAutoScalingUpdate": window_with_policy(),
                "GlobalSecondaryIndexUpdates": [{
                    "IndexName": INDEX,
                    "ProvisionedWriteCapacityAutoScalingUpdate": window(),
                }],
            }),
            refused: true,
        },
        UpdateRow {
            case: "an update stating that scaling is NOT being disabled, with no policy",
            members: json!({
                "ProvisionedWriteCapacityAutoScalingUpdate": {
                    "MinimumUnits": 1,
                    "MaximumUnits": 10,
                    "AutoScalingDisabled": false,
                },
            }),
            refused: true,
        },
        UpdateRow {
            case: "an update that disables auto scaling, which needs no policy",
            members: json!({
                "ProvisionedWriteCapacityAutoScalingUpdate": {"AutoScalingDisabled": true},
            }),
            refused: false,
        },
        UpdateRow {
            case: "an update stating the policy that steers the capacity",
            members: json!({"ProvisionedWriteCapacityAutoScalingUpdate": window_with_policy()}),
            refused: false,
        },
    ]
}

/// The request one row states over `name`: its members, with the table it addresses.
fn update_request(name: &str, members: &Value) -> Value {
    let mut request = members.clone();
    request["TableName"] = json!(name);
    request
}

#[tokio::test]
async fn an_update_stating_no_scaling_policy_is_refused_before_the_global_table_is_resolved() {
    let router = emulator();
    // A global table, a table that is no global table, and a name no table answers to: what
    // the store holds for the addressed name is what the refusal about the UPDATE must not
    // depend on.
    let global = "RequestFacts.Global";
    let standalone = "RequestFacts.Standalone";
    create_table(&router, global).await;
    create_table(&router, standalone).await;
    ok_in(
        &router,
        REGION,
        "UpdateTable",
        json!({
            "TableName": global,
            "ReplicaUpdates": [{"Create": {"RegionName": "eu-west-1"}}],
        }),
    )
    .await;
    table_when(&router, "the replication group", REGION, global, |table| {
        table["TableStatus"] == json!("ACTIVE")
            && table["Replicas"].as_array().is_some_and(|replicas| {
                !replicas.is_empty()
                    && replicas
                        .iter()
                        .all(|replica| replica["ReplicaStatus"] == json!("ACTIVE"))
            })
    })
    .await;

    for name in [global, standalone, "RequestFacts.NoSuchTable"] {
        let is_global = name == global;
        for row in update_rows() {
            let case = format!("{}: addressing {name}", row.case);
            let (status, body) = call_in(
                &router,
                REGION,
                "UpdateTableReplicaAutoScaling",
                update_request(name, &row.members),
            )
            .await;
            if row.refused {
                assert_eq!(
                    (status, error_code(&body), message(&body)),
                    (400, "ValidationException".to_string(), policy_required(name)),
                    "case {case:?}: expected the refusal about the settings update, got \
                     {status} with {body}"
                );
            } else if is_global {
                assert_eq!(
                    status, 200,
                    "case {case:?}: an update that states what it must is served, got {status} \
                     with {body}"
                );
            } else {
                // Past the validation stage, a name that is no global table's is the miss
                // this operation models — which is what the rows above must NOT be answered
                // with.
                assert_eq!(
                    (status, error_code(&body), message(&body)),
                    (
                        400,
                        "ResourceNotFoundException".to_string(),
                        format!("Global table with name: '{name}' does not exist.")
                    ),
                    "case {case:?}: expected the missing global table, got {status} with {body}"
                );
            }
        }
    }

    // A refused update configured nothing: the group reports the settings only the served
    // rows wrote, under the capacity they named.
    let described = ok_in(
        &router,
        REGION,
        "DescribeTableReplicaAutoScaling",
        json!({"TableName": global}),
    )
    .await["TableAutoScalingDescription"]
        .clone();
    let local = described["Replicas"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|replica| replica["RegionName"] == json!(REGION))
        .unwrap_or(Value::Null);
    let write = &local["ReplicaProvisionedWriteCapacityAutoScalingSettings"];
    assert_eq!(
        (
            write["MinimumUnits"].clone(),
            write["MaximumUnits"].clone(),
            write["ScalingPolicies"][0]["PolicyName"].clone(),
            local["ReplicaProvisionedReadCapacityAutoScalingSettings"].clone(),
        ),
        (
            json!(1),
            json!(10),
            json!("steers-the-capacity"),
            Value::Null,
        ),
        "case \"the refused updates configured nothing\": expected only the served rows' \
         settings, got {described}"
    );
}

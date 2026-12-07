// SPDX-License-Identifier: CC0-1.0

//! What an update that REPLACES an `AWS::DynamoDB::Table` reports, and what becomes of the
//! table it replaced, end to end over the awsQuery wire and Amazon DynamoDB's own wire.
//!
//! RULE under test: **an update that asks a resource for a value one of its create-only
//! properties cannot take REPLACES that resource inside the update, so the logical resource's
//! events for that update belong to the UPDATE family — `UPDATE_IN_PROGRESS` announcing that a
//! new physical resource is being created, `UPDATE_IN_PROGRESS` reporting that create
//! initiated, then `UPDATE_COMPLETE` carrying the NEW physical id — and what becomes of the
//! OLD physical resource is that resource's own `UpdateReplacePolicy`: `Retain` asks nothing of
//! the owning service and records one `DELETE_SKIPPED` against the old physical id, while any
//! other value deletes the old resource and records `DELETE_IN_PROGRESS` then
//! `DELETE_COMPLETE` against it.**
//!
//! Without it a client that follows `DescribeStackEvents` to decide whether an update replaced
//! a resource cannot tell a replacement from an unrelated create, and a table declared with
//! `UpdateReplacePolicy: Retain` — whose whole point is to outlive the replacement so its items
//! can be migrated or rolled back to — is destroyed with every item in it.
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` value
//! (absent, and each of the three the attribute publishes) and the shape of the declared table
//! (a hash-only key schema under the provisioned capacity mode, and a hash-and-range one under
//! on-demand). Renaming the table is only HOW each row forces the replacement; what each row
//! turns on is the policy.
//!
//! Every row drives three revisions of one stack, which is the sequence a client that migrates
//! a table makes: the create, an IN-PLACE update of a property `UpdateTable` takes (so the
//! replacement that follows is the stack's third operation and follows an update of the table
//! rather than its create), then the revision that renames it.
//!
//! Every assertion is a client's: the stack is read through `DescribeStackEvents` and
//! `DescribeStackResources`, and the tables through Amazon DynamoDB's own `DescribeTable` and
//! `GetItem` — so a table reported as retained is one that service really still holds, with the
//! item written into it before the update.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dynamodb_table_resources::{describe_table, dynamodb};
use crate::harness::{
    call, create_stack, member, router, settled_stack_status, xml_text, REGION,
};
use crate::replacement_update_retention::{recorded_resources, replacement_events, Event};
use crate::stack_owned_secret_teardown::error_code;

/// The statuses this suite reads, written out as the wire spells them rather than through the
/// service's own constants, so a change to one of those cannot keep this check green. Source:
/// the model's `ResourceStatus` enumeration (`UPDATE_IN_PROGRESS`, `UPDATE_COMPLETE`,
/// `DELETE_IN_PROGRESS`, `DELETE_COMPLETE`, `DELETE_SKIPPED`) and `StackStatus`
/// (`CREATE_COMPLETE`, `UPDATE_COMPLETE`, `DELETE_COMPLETE`).
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";
const STACK_CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const STACK_UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const STACK_DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The `ResourceStatusReason` sentences the two events of a replacement carry, written out for
/// the same reason: the model documents no event wording, so these are recorded behaviour —
/// fixed text naming no id or value of any request.
const REPLACEMENT_ANNOUNCED: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";
const CREATION_INITIATED: &str = "Resource creation Initiated";

/// The values `UpdateReplacePolicy` takes, as a template states them.
const POLICY_DELETE: &str = "Delete";
const POLICY_RETAIN: &str = "Retain";
const POLICY_SNAPSHOT: &str = "Snapshot";

/// The logical id the replaced table is declared under in every revision below.
const LOGICAL_ID: &str = "Table";

/// The partition-key attribute every row's table is keyed by.
const PARTITION_KEY: &str = "pk";

/// The sort-key attribute the two-key rows add.
const SORT_KEY: &str = "sk";

/// The partition-key value of the item written before the replacing update, which a retained
/// table must still answer with afterwards.
const ITEM_KEY: &str = "the-item-the-retained-table-keeps";

/// The shape of the declared table, which is the second thing the rows vary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// A hash-only key schema under the provisioned capacity mode, which is what the
    /// `ProvisionedThroughput` property states the capacity of.
    HashOnlyProvisioned,
    /// A hash-and-range key schema under the on-demand mode, which states no capacity at all.
    HashAndRangeOnDemand,
}

impl Shape {
    /// The key schema, the attribute definitions and the capacity properties of this shape, as
    /// `AWS::DynamoDB::Table` publishes them (`CreateTable`'s own members under the same
    /// names).
    ///
    /// `retouched` is whether the revision also carries this shape's IN-PLACE change — a
    /// property `UpdateTable` takes on the table that exists, so the revision that introduces
    /// it changes the table rather than replacing it.
    fn properties(self, name: &str, retouched: bool) -> Value {
        match self {
            Self::HashOnlyProvisioned => json!({
                "TableName": name,
                "AttributeDefinitions": [{"AttributeName": PARTITION_KEY, "AttributeType": "S"}],
                "KeySchema": [{"AttributeName": PARTITION_KEY, "KeyType": "HASH"}],
                "BillingMode": "PROVISIONED",
                "ProvisionedThroughput": {
                    "ReadCapacityUnits": if retouched { 2 } else { 1 },
                    "WriteCapacityUnits": 1,
                },
            }),
            Self::HashAndRangeOnDemand => json!({
                "TableName": name,
                "AttributeDefinitions": [
                    {"AttributeName": PARTITION_KEY, "AttributeType": "S"},
                    {"AttributeName": SORT_KEY, "AttributeType": "N"},
                ],
                "KeySchema": [
                    {"AttributeName": PARTITION_KEY, "KeyType": "HASH"},
                    {"AttributeName": SORT_KEY, "KeyType": "RANGE"},
                ],
                "BillingMode": "PAY_PER_REQUEST",
                "TableClass": if retouched {
                    "STANDARD_INFREQUENT_ACCESS"
                } else {
                    "STANDARD"
                },
            }),
        }
    }

    /// The KEY of the item a row writes before the update, which carries the sort key only
    /// where the shape declares one.
    fn item_key(self) -> Value {
        match self {
            Self::HashOnlyProvisioned => json!({PARTITION_KEY: {"S": ITEM_KEY}}),
            Self::HashAndRangeOnDemand => {
                json!({PARTITION_KEY: {"S": ITEM_KEY}, SORT_KEY: {"N": "1"}})
            }
        }
    }
}

/// One revision's template: the table under the physical name `name`, carrying `policy` as its
/// `UpdateReplacePolicy` when the row declares one, with the table's ARN as an output so the
/// identifier the stack publishes is a client's to read.
fn template(shape: Shape, name: &str, policy: Option<&str>, retouched: bool) -> String {
    let mut declaration = json!({
        "Type": "AWS::DynamoDB::Table",
        "Properties": shape.properties(name, retouched),
    });
    if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    json!({
        "Resources": {LOGICAL_ID: declaration},
        "Outputs": {
            "TableArn": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "Arn"]}},
        },
    })
    .to_string()
}

/// The refusal Amazon DynamoDB answers a read of a table it does not hold with
/// (`ResourceNotFoundException`, that service's own modelled error for the shape), and the
/// status every answering read reports a usable table under.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const TABLE_ACTIVE: &str = "ACTIVE";

/// The message such an answer carries, under either spelling an AWS JSON error uses for it.
///
/// The error CODE is read through the one reader this test crate already has for an awsJson
/// refusal (`stack_owned_secret_teardown::error_code`); the message has no shared reader, and
/// which of the two spellings an answer carries is the serializer's choice.
fn error_message(answered: &Value) -> String {
    answered["message"]
        .as_str()
        .or(answered["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// Whether Amazon DynamoDB still holds the table `name`, and — where it does — the item the row
/// wrote into it, so a table reported as retained is one that still serves its own data.
///
/// `None` is that service answering that it holds no such table, which is what says a replaced
/// table was really deleted rather than merely dropped from the stack's records.
async fn still_held(router: &MultiServiceRouter, shape: Shape, name: &str) -> Option<Value> {
    let described = describe_table(router, name).await?;
    assert_eq!(
        described["TableStatus"].as_str(),
        Some(TABLE_ACTIVE),
        "expected {name:?} to be reported usable, got {described}"
    );
    // A table that service holds serves its own item reads, so a refused read is a failure of
    // this reader rather than an answer about the item: it is asserted here, and never reported
    // as a table holding nothing.
    let (code, read) = dynamodb(
        router,
        "GetItem",
        &json!({"TableName": name, "Key": shape.item_key(), "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        code, 200,
        "expected the item read of {name:?} to be served, got {code} {read}"
    );
    Some(read.get("Item").cloned().unwrap_or(Value::Null))
}

/// One row: the shape of the table, the `UpdateReplacePolicy` its declaration carries and the
/// two names the two revisions ask for.
struct Row {
    case: &'static str,
    stack: &'static str,
    shape: Shape,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    first: &'static str,
    second: &'static str,
    /// Whether the OLD table must survive the replacement — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows: every value `UpdateReplacePolicy` takes and a declaration stating none, over the
/// two declared table shapes.
///
/// The policy values are the three the attribute publishes — `Delete`, `Retain` and `Snapshot`
/// — written out as a template states them; a declaration stating none gets `Delete`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a table renamed with no UpdateReplacePolicy declared",
            stack: "replaced-table-default",
            shape: Shape::HashOnlyProvisioned,
            policy: None,
            first: "replaced-table-default-one",
            second: "replaced-table-default-two",
            retains_the_old: false,
        },
        Row {
            case: "a table renamed under UpdateReplacePolicy Delete",
            stack: "replaced-table-delete",
            shape: Shape::HashOnlyProvisioned,
            policy: Some(POLICY_DELETE),
            first: "replaced-table-delete-one",
            second: "replaced-table-delete-two",
            retains_the_old: false,
        },
        Row {
            // "For resources that support snapshots, CloudFormation creates a snapshot for the
            // resource before deleting it" — Amazon DynamoDB's `DeleteTable` takes no
            // final-snapshot member, so there is none to take and the old table is deleted.
            case: "a table renamed under UpdateReplacePolicy Snapshot, a type its service takes \
                   no snapshot of",
            stack: "replaced-table-snapshot",
            shape: Shape::HashOnlyProvisioned,
            policy: Some(POLICY_SNAPSHOT),
            first: "replaced-table-snapshot-one",
            second: "replaced-table-snapshot-two",
            retains_the_old: false,
        },
        Row {
            case: "a table renamed under UpdateReplacePolicy Retain",
            stack: "replaced-table-retain",
            shape: Shape::HashOnlyProvisioned,
            policy: Some(POLICY_RETAIN),
            first: "replaced-table-retain-one",
            second: "replaced-table-retain-two",
            retains_the_old: true,
        },
        Row {
            case: "a two-key on-demand table renamed under UpdateReplacePolicy Retain",
            stack: "replaced-table-retain-range",
            shape: Shape::HashAndRangeOnDemand,
            policy: Some(POLICY_RETAIN),
            first: "replaced-table-retain-range-one",
            second: "replaced-table-retain-range-two",
            retains_the_old: true,
        },
        Row {
            case: "a two-key on-demand table renamed with no UpdateReplacePolicy declared",
            stack: "replaced-table-default-range",
            shape: Shape::HashAndRangeOnDemand,
            policy: None,
            first: "replaced-table-default-range-one",
            second: "replaced-table-default-range-two",
            retains_the_old: false,
        },
    ]
}

/// The row whose `case` is `case`, which is how each test below names the one it drives: the
/// table stays ONE table spanning the class, and each row is run by a test of its own so the
/// rows run beside each other rather than one after another.
fn row(case: &str) -> Row {
    rows()
        .into_iter()
        .find(|row| row.case == case)
        .unwrap_or_else(|| panic!("the rows carry the case {case:?}"))
}

/// RULE: see the module header — a replacement reports the UPDATE family on the logical
/// resource, and the fate of the table it replaced is that declaration's `UpdateReplacePolicy`.
#[tokio::test]
async fn a_table_replaced_with_no_policy_declared_is_deleted() {
    Box::pin(a_replacement_reports_an_update_and_honours_the_policy(row(
        "a table renamed with no UpdateReplacePolicy declared",
    )))
    .await;
}

/// RULE: see the module header.
#[tokio::test]
async fn a_table_replaced_under_delete_is_deleted() {
    Box::pin(a_replacement_reports_an_update_and_honours_the_policy(row(
        "a table renamed under UpdateReplacePolicy Delete",
    )))
    .await;
}

/// RULE: see the module header.
#[tokio::test]
async fn a_table_replaced_under_snapshot_is_deleted() {
    Box::pin(a_replacement_reports_an_update_and_honours_the_policy(row(
        "a table renamed under UpdateReplacePolicy Snapshot, a type its service takes no \
         snapshot of",
    )))
    .await;
}

/// RULE: see the module header.
#[tokio::test]
async fn a_table_replaced_under_retain_outlives_the_replacement() {
    Box::pin(a_replacement_reports_an_update_and_honours_the_policy(row(
        "a table renamed under UpdateReplacePolicy Retain",
    )))
    .await;
}

/// RULE: see the module header.
#[tokio::test]
async fn a_two_key_table_replaced_under_retain_outlives_the_replacement() {
    Box::pin(a_replacement_reports_an_update_and_honours_the_policy(row(
        "a two-key on-demand table renamed under UpdateReplacePolicy Retain",
    )))
    .await;
}

/// RULE: see the module header.
#[tokio::test]
async fn a_two_key_table_replaced_with_no_policy_declared_is_deleted() {
    Box::pin(a_replacement_reports_an_update_and_honours_the_policy(row(
        "a two-key on-demand table renamed with no UpdateReplacePolicy declared",
    )))
    .await;
}

/// One row, end to end: see the module header for the rule it asserts.
async fn a_replacement_reports_an_update_and_honours_the_policy(row: Row) {
    // One scope for the row's own bindings, so every assertion below reads the same `case`.
    {
        let Row {
            case,
            stack,
            shape,
            policy,
            first,
            second,
            retains_the_old,
        } = row;
        let router = router();

        // The revision that CREATES the table, under the first name.
        let (code, body) =
            create_stack(&router, stack, &template(shape, first, policy, false), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {body}"
        );
        // A DELETED stack is no longer reported under its NAME, so the read that waits out the
        // deletion below addresses it by the id the create minted.
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: expected CreateStack to report a StackId, got {body}"
        );
        let created = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            created,
            STACK_CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );

        // ...and the item a client writes into it, which is the data a retained table keeps.
        let mut item = shape.item_key();
        item["payload"] = json!({"S": case});
        let (code, written) = dynamodb(
            &router,
            "PutItem",
            &json!({"TableName": first, "Item": item.clone()}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the write into {first:?} to be served, got {code} {written}"
        );
        let before = still_held(&router, shape, first).await;
        assert_eq!(
            before,
            Some(item),
            "case {case:?}: expected DynamoDB to hold the item written into {first:?}, got \
             {before:?}"
        );

        // ...then the revision that changes a property `UpdateTable` takes, which the table
        // that exists CAN take: that update is applied IN PLACE, so the logical resource keeps
        // the physical id it has and the replacement below follows an update of the table
        // rather than its create.
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member("TemplateBody", &template(shape, first, policy, true)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the in-place update must be accepted, got {code} {body}"
        );
        let retouched = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            retouched,
            STACK_UPDATE_COMPLETE,
            "case {case:?}: expected the in-place update to complete, got {retouched:?}"
        );
        let recorded = recorded_resources(case, &router, stack).await;
        assert!(
            recorded
                .iter()
                .any(|(logical, physical)| logical == LOGICAL_ID && physical == first),
            "case {case:?}: expected the in-place update to keep {first:?}, got {recorded:?}"
        );
        // The events of that update are the logical resource's own, so the replacement's are
        // the ones added AFTER them.
        let in_place = replacement_events(case, &router, stack, LOGICAL_ID).await;
        assert_eq!(
            in_place
                .iter()
                .map(|event| event.status.as_str())
                .collect::<Vec<&str>>(),
            vec![UPDATE_IN_PROGRESS, UPDATE_COMPLETE],
            "case {case:?}: expected the in-place update to report one UPDATE pair, got \
             {in_place:?}"
        );

        // ...and the revision that asks for another TableName, which is a create-only property:
        // the update REPLACES the table.
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member("TemplateBody", &template(shape, second, policy, true)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the update must be accepted, got {code} {body}"
        );
        let updated = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            updated,
            STACK_UPDATE_COMPLETE,
            "case {case:?}: expected the replacing update to complete, got {updated:?}"
        );

        // The replacement is announced, initiated and completed as the UPDATE's own, under the
        // NEW physical id.
        let whole_stream = replacement_events(case, &router, stack, LOGICAL_ID).await;
        let events: Vec<Event> = whole_stream
            .get(in_place.len()..)
            .unwrap_or_default()
            .to_vec();
        let announced = vec![
            Event {
                status: UPDATE_IN_PROGRESS.to_string(),
                reason: Some(REPLACEMENT_ANNOUNCED.to_string()),
                physical_id: Some(String::new()),
            },
            Event {
                status: UPDATE_IN_PROGRESS.to_string(),
                reason: Some(CREATION_INITIATED.to_string()),
                physical_id: Some(second.to_string()),
            },
            Event {
                status: UPDATE_COMPLETE.to_string(),
                reason: None,
                physical_id: Some(second.to_string()),
            },
        ];
        assert_eq!(
            events.get(..announced.len()).unwrap_or_default(),
            announced.as_slice(),
            "case {case:?}: expected the replacement to be announced, initiated and completed \
             as {announced:?}, got {events:?}"
        );

        // What the cleanup phase did with the OLD table, as the event stream reports it: the
        // statuses the policy owes, in order, and nothing else...
        let cleanup: Vec<Event> = events[announced.len()..].to_vec();
        let owed: Vec<&str> = if retains_the_old {
            vec![DELETE_SKIPPED]
        } else {
            vec![DELETE_IN_PROGRESS, DELETE_COMPLETE]
        };
        assert_eq!(
            cleanup
                .iter()
                .map(|event| event.status.as_str())
                .collect::<Vec<&str>>(),
            owed,
            "case {case:?}: expected the cleanup of the replaced table to report {owed:?} and \
             nothing else, got {cleanup:?}"
        );
        // ...and the event that CONCLUDES it names the OLD table, carrying no reason: nothing
        // failed, so there is nothing to explain.
        let concluded = cleanup.last().expect("the cleanup reports a conclusion");
        assert_eq!(
            (concluded.physical_id.as_deref(), concluded.reason.as_deref()),
            (Some(first), None),
            "case {case:?}: expected {} to name {first:?} with no reason, got {concluded:?}",
            concluded.status
        );

        // ...and as Amazon DynamoDB answers: the replacement is there, and the table it
        // replaced survived the update exactly where the policy retains it, with its item.
        assert!(
            still_held(&router, shape, second).await.is_some(),
            "case {case:?}: expected DynamoDB to hold the replacement {second:?}"
        );
        let old = still_held(&router, shape, first).await;
        if retains_the_old {
            assert_eq!(
                old, before,
                "case {case:?}: expected {first:?} to be left exactly as the create left it, \
                 got {old:?}"
            );
        } else {
            assert_eq!(
                old, None,
                "case {case:?}: expected {first:?} to be deleted by the cleanup, got {old:?}"
            );
        }

        // The stack records exactly one resource under the logical id, and it is the
        // replacement: the record of the table it replaced is gone either way.
        let recorded = recorded_resources(case, &router, stack).await;
        let under_the_logical_id: Vec<&(String, String)> = recorded
            .iter()
            .filter(|(logical, _)| logical == LOGICAL_ID)
            .collect();
        assert_eq!(
            under_the_logical_id.len(),
            1,
            "case {case:?}: expected exactly one record under {LOGICAL_ID:?}, got {recorded:?}"
        );
        assert_eq!(
            under_the_logical_id[0].1, second,
            "case {case:?}: expected the record to name the replacement, got {:?}",
            under_the_logical_id[0].1
        );

        // And a retained table outlives the stack as well: the stack released it, so its own
        // deletion owes no call about it, while the replacement it manages is deleted.
        let (code, body) = call(&router, "DeleteStack", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the deletion must be accepted, got {code} {body}"
        );
        let deleted = settled_stack_status(case, &router, REGION, &stack_id).await;
        assert_eq!(
            deleted,
            STACK_DELETE_COMPLETE,
            "case {case:?}: expected the deletion to complete, got {deleted:?}"
        );
        // ...so a client that reads the table the stack managed is refused as a missing table,
        // under that service's own code and wording.
        let (code, refused) =
            dynamodb(&router, "DescribeTable", &json!({"TableName": second})).await;
        assert_eq!(
            (code, error_code(case, &refused).as_str()),
            (400, RESOURCE_NOT_FOUND),
            "case {case:?}: expected DescribeTable on the deleted {second:?} to be refused as a \
             missing table, got {code} {refused}"
        );
        assert_eq!(
            error_message(&refused),
            format!("Requested resource not found: Table: {second} not found"),
            "case {case:?}: expected the missing-table refusal's own wording, got {refused}"
        );
        assert_eq!(
            still_held(&router, shape, first).await,
            if retains_the_old { before } else { None },
            "case {case:?}: expected {first:?} to {} the stack's deletion",
            if retains_the_old {
                "outlive"
            } else {
                "have been gone before"
            }
        );
    }
}

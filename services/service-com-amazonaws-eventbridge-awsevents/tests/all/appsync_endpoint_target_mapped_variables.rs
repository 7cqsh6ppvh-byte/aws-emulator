// SPDX-License-Identifier: CC0-1.0

//! What an AWS AppSync GraphQL ENDPOINT target's `InputTransformer` renders is what fills the
//! variables of the operation EventBridge executes on that API — read where a client reads
//! it: in the item the field's VTL mapping-template resolver wrote to the table.
//!
//! The RULE asserted here: a target whose `AppSyncParameters.GraphQLOperation` declares named
//! variables is executed with the JSON object the target's input rendered as those variables,
//! member by member — every `<key>` placeholder of the `InputTemplate` standing for what the
//! path `InputPathsMap` holds for that key selects out of the matched event, wherever in the
//! event that place is and under whatever name the map gives it, with the template's own
//! characters delivered as written and the reserved placeholders filled from the delivery
//! rather than from the event. So the side effect the executed operation has carries exactly
//! the mapped values, and an event the rule's pattern does not match fills nothing at all.
//!
//! The rows span what the rule generalises over: WHERE the mapped value is read from (a
//! member of the detail, a nested member of it, an element of a list in it, a member of the
//! envelope, the hyphenated detail type) and HOW the placeholder is written (as a JSON value,
//! inside one of the template's own strings with literal characters around it, and one
//! EventBridge fills itself from the delivery).
//!
//! The harness is the one [`crate::appsync_field_target_delivery`] owns: EventBridge with
//! AppSync, Amazon DynamoDB, IAM, the token service and Amazon SQS beside it on one engine,
//! and an `AWS_IAM` API whose `Mutation.putItem` is defined by the VTL request/response
//! mapping templates AWS documents for an `AMAZON_DYNAMODB` data source.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{InvocationOutcome, SERVICE_PRINCIPAL};

use crate::appsync_field_target_delivery::{
    dead_letters, emulator, endpoint_arn, events, given_api, given_dead_letter_queue, given_role,
    given_table, item, outcomes, Emulator, APPSYNC_PRINCIPAL, PUT_OPERATION, SOURCE,
};

/// The IAM action a delivery to an AppSync target performs, which the target's role holds.
const GRAPHQL_ACTION: &str = "appsync:GraphQL";

/// The id of the one target every rule below carries.
const TARGET_ID: &str = "graphql";

/// What the mutation's `kind` variable must have been filled with: a value the row's own event
/// carries, or a part of the delivery whose text the case only knows at run time.
#[derive(Debug)]
enum Kind {
    /// The text the row's mapped place of the event holds.
    Text(&'static str),
    /// The event's `source` member.
    Source,
    /// The event's `detail-type` member, which this case names after itself.
    DetailType,
    /// The name of the rule that matched, which EventBridge fills itself.
    RuleName,
}

/// One row: what the target's `InputTransformer` states, the event it is handed, and the
/// variables that rendering has to have filled, read off the item the mutation wrote.
struct Row {
    case: &'static str,
    /// `InputTransformer$InputPathsMap` and `InputTransformer$InputTemplate`.
    paths: Value,
    template: &'static str,
    /// The detail the row's event is published with.
    detail: Value,
    /// The value the `id` variable must have been filled with, which is the key the item the
    /// mutation wrote is held under.
    id: &'static str,
    /// The value the `kind` variable must have been filled with.
    kind: Kind,
}

/// The rows of the table, each mapping the operation's two variables out of a different place
/// of the event, written as a different form of placeholder.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "paths renamed on the way in, one of them a nested member of the detail",
            paths: json!({"itemId": "$.detail.ref", "label": "$.detail.meta.kind"}),
            template: r#"{"id": <itemId>, "kind": <label>}"#,
            detail: json!({
                "ref": "renamed-paths",
                "meta": {"kind": "nested-widget"},
                "unmapped": "nothing of this travels",
            }),
            id: "renamed-paths",
            kind: Kind::Text("nested-widget"),
        },
        Row {
            case: "placeholders inside the template's own strings, with literal text around one",
            paths: json!({"itemId": "$.detail.ref", "label": "$.detail.kind"}),
            template: r#"{"id": "<itemId>", "kind": "kind-<label>"}"#,
            detail: json!({"ref": "quoted-placeholders", "kind": "widget"}),
            id: "quoted-placeholders",
            kind: Kind::Text("kind-widget"),
        },
        Row {
            case: "a member of the envelope rather than of the detail",
            paths: json!({"itemId": "$.detail.ref", "src": "$.source"}),
            template: r#"{"id": <itemId>, "kind": <src>}"#,
            detail: json!({"ref": "from-the-envelope"}),
            id: "from-the-envelope",
            kind: Kind::Source,
        },
        Row {
            case: "the detail type, whose member name carries a hyphen",
            paths: json!({"itemId": "$.detail.ref", "dt": "$.detail-type"}),
            template: r#"{"id": <itemId>, "kind": <dt>}"#,
            detail: json!({"ref": "from-the-detail-type"}),
            id: "from-the-detail-type",
            kind: Kind::DetailType,
        },
        Row {
            case: "an element of a list the detail carries",
            paths: json!({"itemId": "$.detail.ref", "second": "$.detail.kinds[1]"}),
            template: r#"{"id": <itemId>, "kind": <second>}"#,
            detail: json!({"ref": "from-a-list", "kinds": ["gadget", "widget"]}),
            id: "from-a-list",
            kind: Kind::Text("widget"),
        },
        Row {
            case: "a placeholder EventBridge fills from the delivery rather than from the event",
            paths: json!({"itemId": "$.detail.ref"}),
            template: r#"{"id": <itemId>, "kind": "<aws.events.rule-name>"}"#,
            detail: json!({"ref": "from-the-delivery"}),
            id: "from-the-delivery",
            kind: Kind::RuleName,
        },
    ]
}

/// The rule of one row, matching that row's own `detail-type` so no row sees another's event,
/// with the one AppSync endpoint target the row describes.
async fn given_rule(
    emulator: &Emulator,
    case: &str,
    rule: &str,
    detail_type: &str,
    target: Value,
) {
    let (status, written) = events(
        emulator,
        "PutRule",
        &json!({
            "Name": rule,
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [detail_type],
            })
            .to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRule answered {status} {written}"
    );
    let (status, bound) = events(
        emulator,
        "PutTargets",
        &json!({"Rule": rule, "Targets": [target]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutTargets answered {status} {bound}"
    );
    assert_eq!(
        bound["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {bound}"
    );
}

/// Publish ONE event of this row, carrying `detail`, which the row's own rule alone matches.
async fn publish(emulator: &Emulator, case: &str, detail_type: &str, detail: &Value) {
    let (status, published) = events(
        emulator,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": SOURCE,
                "DetailType": detail_type,
                "Detail": detail.to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutEvents answered {status} {published}"
    );
    assert_eq!(
        published["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents reported a failed entry: {published}"
    );
}

/// What a target's `InputTransformer` renders is what fills the variables of the operation the
/// AppSync endpoint executes, so the item the mutation's VTL resolver writes carries the mapped
/// values — whatever place of the event each was read from and however its placeholder was
/// written.
#[tokio::test]
async fn a_transformers_rendering_fills_the_appsync_operations_variables() {
    let setup = "the API every row of the mapping table delivers to";
    let emulator = emulator();
    let table_arn = given_table(&emulator, setup).await;
    let data_source_role = given_role(
        &emulator,
        setup,
        "appsync-items",
        APPSYNC_PRINCIPAL,
        Some(("dynamodb:*", &table_arn)),
    )
    .await;
    let api = given_api(&emulator, setup, &data_source_role).await;
    let target_arn = endpoint_arn(&api.api_id);
    let role = given_role(
        &emulator,
        setup,
        "events-graphql",
        SERVICE_PRINCIPAL,
        Some((GRAPHQL_ACTION, "*")),
    )
    .await;

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let rule = format!("mapped-variables-{index}");
        let detail_type = format!("Mapped {index}");
        let (queue_url, queue_arn) =
            given_dead_letter_queue(&emulator, case, &format!("mapped-dlq-{index}")).await;
        given_rule(
            &emulator,
            case,
            &rule,
            &detail_type,
            json!({
                "Id": TARGET_ID,
                "Arn": target_arn,
                "RoleArn": role,
                "AppSyncParameters": {"GraphQLOperation": PUT_OPERATION},
                "InputTransformer": {
                    "InputPathsMap": row.paths,
                    "InputTemplate": row.template,
                },
                "RetryPolicy": {"MaximumRetryAttempts": 0},
                "DeadLetterConfig": {"Arn": queue_arn},
            }),
        )
        .await;

        publish(&emulator, case, &detail_type, &row.detail).await;

        // The delivery was made: the handover the rule recorded is one the API answered.
        let recorded = outcomes(&emulator, &rule);
        assert!(
            matches!(recorded.as_slice(), [InvocationOutcome::Invoked]),
            "case {case:?}: expected the one handover the API answered, got {recorded:?}"
        );

        // And what the operation's variables were, read off what the mutation wrote.
        let expected_kind = match row.kind {
            Kind::Text(text) => text.to_string(),
            Kind::Source => SOURCE.to_string(),
            Kind::DetailType => detail_type.clone(),
            Kind::RuleName => rule.clone(),
        };
        let held = item(&emulator, case, row.id).await;
        assert_eq!(
            held,
            Some(json!({"id": {"S": row.id}, "kind": {"S": expected_kind}})),
            "case {case:?}: expected the item the mapped variables wrote, keyed {:?} and of \
             kind {expected_kind:?}, got {held:?}",
            row.id
        );

        let parked = dead_letters(&emulator, case, &queue_url).await;
        assert!(
            parked.is_empty(),
            "case {case:?}: a delivery the API answered parks nothing, got {parked:?}"
        );
    }
}

/// The same mapping, under a rule whose pattern also constrains a member of the detail: the
/// event that matches is executed with the mapped variables, and an event differing from that
/// pattern in CASE alone matches nothing, so no operation is executed for it at all — nothing
/// is written under its id and nothing is parked.
#[tokio::test]
async fn a_near_miss_event_fills_no_variables_of_the_appsync_operation() {
    let case = "a rule constraining a member of the detail";
    let emulator = emulator();
    let table_arn = given_table(&emulator, case).await;
    let data_source_role = given_role(
        &emulator,
        case,
        "appsync-items",
        APPSYNC_PRINCIPAL,
        Some(("dynamodb:*", &table_arn)),
    )
    .await;
    let api = given_api(&emulator, case, &data_source_role).await;
    let role = given_role(
        &emulator,
        case,
        "events-graphql",
        SERVICE_PRINCIPAL,
        Some((GRAPHQL_ACTION, "*")),
    )
    .await;
    let rule = "mapped-variables-near-miss";
    let detail_type = "ItemArrived";
    let matched_kind = "widget";
    let (queue_url, queue_arn) = given_dead_letter_queue(&emulator, case, "near-miss-dlq").await;

    let (status, written) = events(
        &emulator,
        "PutRule",
        &json!({
            "Name": rule,
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [detail_type],
                "detail": {"kind": [matched_kind]},
            })
            .to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRule answered {status} {written}"
    );
    let (status, bound) = events(
        &emulator,
        "PutTargets",
        &json!({
            "Rule": rule,
            "Targets": [{
                "Id": TARGET_ID,
                "Arn": endpoint_arn(&api.api_id),
                "RoleArn": role,
                "AppSyncParameters": {"GraphQLOperation": PUT_OPERATION},
                "InputTransformer": {
                    "InputPathsMap": {"itemId": "$.detail.ref", "label": "$.detail.kind"},
                    "InputTemplate": r#"{"id": <itemId>, "kind": <label>}"#,
                },
                "RetryPolicy": {"MaximumRetryAttempts": 0},
                "DeadLetterConfig": {"Arn": queue_arn},
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutTargets answered {status} {bound}"
    );

    // The near misses first, so nothing about the suppression is the pipeline being cold: each
    // differs from the pattern in the CASE of one member it constrains.
    let near_misses: &[(&str, &str, &str, &str)] = &[
        ("a detail member differing in case", "near-detail", detail_type, "Widget"),
        ("a detail type differing in case", "near-detail-type", "itemarrived", matched_kind),
    ];
    for (near_case, id, near_detail_type, kind) in near_misses {
        publish(
            &emulator,
            near_case,
            near_detail_type,
            &json!({"ref": id, "kind": kind}),
        )
        .await;
    }
    publish(
        &emulator,
        case,
        detail_type,
        &json!({"ref": "matched", "kind": matched_kind}),
    )
    .await;

    let delivered = item(&emulator, case, "matched").await;
    assert_eq!(
        delivered,
        Some(json!({"id": {"S": "matched"}, "kind": {"S": matched_kind}})),
        "case {case:?}: expected the matched event's mapped item, got {delivered:?}"
    );
    for (near_case, id, _, _) in near_misses {
        let held = item(&emulator, near_case, id).await;
        assert!(
            held.is_none(),
            "case {near_case:?}: an event the pattern does not match executes no operation, \
             got {held:?}"
        );
    }
    let recorded = outcomes(&emulator, rule);
    assert!(
        matches!(recorded.as_slice(), [InvocationOutcome::Invoked]),
        "case {case:?}: expected the matched event to be the one handover, got {recorded:?}"
    );
    let parked = dead_letters(&emulator, case, &queue_url).await;
    assert!(
        parked.is_empty(),
        "case {case:?}: an event matched by no rule is not undeliverable, so nothing is parked, \
         got {parked:?}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! What a pipe is refused with when its TARGET resource requires a target parameter the
//! configuration does not supply, or when a target parameter is written as a JSON path into
//! the event that is not one, end to end over the wire.
//!
//! Three rules, and each is about the WORDING of the refusal as much as about which
//! configurations are refused:
//!
//! * a target parameter the target RESOURCE requires and the configuration does not supply is
//!   refused with `ValidationException` (400) whose single entry — in the exception's
//!   `ValidationErrorFields` message document and in the modelled `fieldList` alike — names
//!   the `TargetParameters` member that had to carry the configuration
//!   (`TargetParameters.SqsQueueParameters` for an Amazon SQS queue target) and states that a
//!   required target parameter is missing. Neither part is derived from the request, so a row
//!   that changes the queue's name, account or region changes nothing in the refusal. The one
//!   such requirement that comes from the resource rather than from a shape is the message
//!   group a FIFO queue orders its messages by
//!   (`PipeTargetSqsQueueParameters.MessageGroupId`, optional in the model because it is a
//!   property of the queue the `Target` names — a `.fifo` queue — that makes it required);
//! * the same refusal states a `TargetParameters` member whose own SHAPE declares a
//!   `@required` member and that the configuration leaves out altogether — a Kinesis data
//!   stream target's `KinesisStreamParameters`, an Amazon ECS task's, a Batch job's, a
//!   Redshift cluster's, a Timestream table's — because no legal configuration of such a
//!   target omits it;
//! * a target parameter whose value is written as a JSON path into the event has to take the
//!   form the model states for a path-valued target parameter, and one that does not is
//!   refused naming the LEAF member that carried it and echoing the submitted path.
//!
//! So this is where those rules' whole table lives: both which configurations they refuse and
//! what the refusal says, over both writes that can configure a pipe.
//! `tests/all/pipe_configuration_rules.rs` owns the other cross-resource rules and the
//! [`assert_refused`] this suite reaches for rather than copying.
//!
//! Every assertion goes through `MultiServiceRouter::dispatch` — the one path a
//! socket-served request takes — reusing the harness `pipe_lifecycle`, `pipe_update` and
//! `pipe_configuration_rules` already own rather than copying it.

use serde_json::{json, Value};

use crate::pipe_configuration_rules::assert_refused;
use crate::pipe_lifecycle::{create, describe, router, PAST_SETTLE};
use crate::pipe_update::{create_body, update};

const ROLE: &str = "arn:aws:iam::000000000000:role/pipes-role";
const SOURCE_SQS: &str = "arn:aws:sqs:us-west-2:000000000000:orders";

/// The member path the refusal names: the `TargetParameters` member that configures an
/// Amazon SQS queue target. Source: the `SqsQueueParameters` member of
/// `PipeTargetParameters` in `smithy-model/com-amazonaws-pipes-pipes.json`, under the
/// request member that holds it.
const MISSING_FIELD: &str = "TargetParameters.SqsQueueParameters";

/// The sentence it states: fixed text, with nothing taken from the request.
const MISSING_MESSAGE: &str = "Missing required target parameter.";

/// `MessageGroupId`'s own `@length` maximum, from `PipeTargetSqsQueueParameters` in that
/// same model — a group id at the bound is a value the member admits.
const MESSAGE_GROUP_ID_MAX: usize = 100;

/// One row of the `CreatePipe` table: a target and the target parameters the request
/// carries for it.
struct Create {
    /// Also the pipe's name, so every row is independent.
    case: &'static str,
    target: String,
    /// The `TargetParameters` the request carries, or `Value::Null` for a request that
    /// carries none at all.
    target_parameters: Value,
    /// Whether this configuration is one the target resource's requirements admit.
    accepted: bool,
}

/// RULE: a target parameter the pipe's target resource requires and the configuration does
/// not supply is refused with `ValidationException` (400) naming the `TargetParameters`
/// member that had to carry it and stating that a required target parameter is missing —
/// the same entry in the message document and in `fieldList` — and the pipe is not stored;
/// a configuration that supplies it, and a target whose resource requires no such
/// parameter, is accepted and reads back.
///
/// The rows differ along what the rule generalises over: the form the configuration takes
/// (absent altogether, present without the queue's parameters, present with the queue's
/// other parameter, present with an empty value), the value that satisfies it (a literal
/// group, a group at the member's modelled maximum length, a group read from the event by
/// dynamic path), the identity of the queue (name, account, region — none of which the
/// refusal may echo), and the kind of target resource (a FIFO queue, a standard queue, a
/// standard queue whose name merely contains the suffix' letters, a function).
#[tokio::test]
async fn a_missing_required_target_parameter_is_refused_naming_the_member_that_had_to_carry_it() {
    let at_the_bound = "g".repeat(MESSAGE_GROUP_ID_MAX);
    let rows = vec![
        Create {
            case: "fifo-with-no-target-parameters",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: Value::Null,
            accepted: false,
        },
        Create {
            case: "fifo-with-only-an-input-template",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: json!({"InputTemplate": "<$.body>"}),
            accepted: false,
        },
        Create {
            case: "fifo-with-the-queues-other-parameter-only",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: json!({
                "SqsQueueParameters": {"MessageDeduplicationId": "dedupe-1"},
            }),
            accepted: false,
        },
        Create {
            case: "fifo-with-an-empty-group",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: json!({"SqsQueueParameters": {"MessageGroupId": ""}}),
            accepted: false,
        },
        Create {
            // Another account, another region, another queue name: the refusal states the
            // same member path and the same sentence, because neither comes from the
            // request.
            case: "another-accounts-fifo-queue-in-another-region",
            target: "arn:aws:sqs:eu-west-1:111122223333:eu-orders.fifo".to_string(),
            target_parameters: Value::Null,
            accepted: false,
        },
        Create {
            case: "fifo-with-a-group",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: json!({"SqsQueueParameters": {"MessageGroupId": "orders"}}),
            accepted: true,
        },
        Create {
            case: "fifo-with-a-group-at-the-members-maximum-length",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: json!({"SqsQueueParameters": {"MessageGroupId": at_the_bound}}),
            accepted: true,
        },
        Create {
            // A group read from each event rather than configured literally is still a
            // group the configuration supplies.
            case: "fifo-with-a-group-read-from-the-event",
            target: "arn:aws:sqs:us-west-2:000000000000:results.fifo".to_string(),
            target_parameters: json!({
                "SqsQueueParameters": {"MessageGroupId": "$.body.group"},
            }),
            accepted: true,
        },
        Create {
            case: "standard-queue-with-no-target-parameters",
            target: "arn:aws:sqs:us-west-2:000000000000:results".to_string(),
            target_parameters: Value::Null,
            accepted: true,
        },
        Create {
            case: "standard-queue-with-parameters-that-carry-no-group",
            target: "arn:aws:sqs:us-west-2:000000000000:results".to_string(),
            target_parameters: json!({"InputTemplate": "$.detail"}),
            accepted: true,
        },
        Create {
            // Only a queue whose name ENDS with the suffix is a FIFO queue, so this
            // standard queue requires nothing.
            case: "standard-queue-whose-name-only-contains-the-suffix",
            target: "arn:aws:sqs:us-west-2:000000000000:fifo-results".to_string(),
            target_parameters: Value::Null,
            accepted: true,
        },
        Create {
            case: "function-target-requires-no-queue-parameters",
            target: "arn:aws:lambda:us-west-2:000000000000:function:handler".to_string(),
            target_parameters: Value::Null,
            accepted: true,
        },
    ];

    for row in rows {
        let router = router();
        let mut extra = json!({});
        if !row.target_parameters.is_null() {
            extra["TargetParameters"] = row.target_parameters.clone();
        }
        let created = create(
            &router,
            row.case,
            create_body(SOURCE_SQS, &row.target, extra),
        )
        .await;

        if row.accepted {
            assert_eq!(
                created.status, 200,
                "case {:?}: this configuration must be accepted, got {created:?}",
                row.case
            );
            let described = describe(&router, row.case).await;
            assert_eq!(
                described.string("Target"),
                row.target,
                "case {:?}: the accepted pipe must read back its target, got {described:?}",
                row.case
            );
            assert_eq!(
                described.member("TargetParameters"),
                &reported_target_parameters(&row.target_parameters),
                "case {:?}: the accepted pipe must read back its target parameters, \
                 got {described:?}",
                row.case
            );
            continue;
        }

        assert_refused(row.case, &created, MISSING_FIELD, MISSING_MESSAGE);
        let described = describe(&router, row.case).await;
        assert_eq!(
            described.status, 404,
            "case {:?}: a refused CreatePipe must have stored no pipe, got {described:?}",
            row.case
        );
    }
}

/// One row of the `UpdatePipe` table: the configuration the pipe is created with and the
/// update that would leave it without the target parameter its target requires.
struct Update {
    /// Also the pipe's name.
    case: &'static str,
    created_target: &'static str,
    /// The `TargetParameters` the pipe is created with, or `Value::Null` for none.
    created_parameters: Value,
    /// The `UpdatePipe` body, which the pipe must be left unchanged by.
    update: Value,
}

/// RULE: the same requirement is checked against what an UPDATE would leave the pipe with,
/// so the refusal reads identically on that write — and a refused update stores nothing,
/// leaving the target and target parameters exactly as they were.
///
/// The rows differ along how the update would lose the parameter: by moving the pipe to a
/// FIFO target under target parameters that carry no group, by replacing the stored target
/// parameters with ones that carry none (the update replaces that object as a whole), and
/// by replacing them with an empty group.
#[tokio::test]
async fn an_update_that_would_leave_a_required_target_parameter_missing_is_refused() {
    const FIFO: &str = "arn:aws:sqs:us-west-2:000000000000:results.fifo";
    const STANDARD: &str = "arn:aws:sqs:us-west-2:000000000000:results";
    let rows = vec![
        Update {
            case: "moved-to-a-fifo-target-with-nothing-to-order-by",
            created_target: STANDARD,
            created_parameters: Value::Null,
            update: json!({"RoleArn": ROLE, "Target": FIFO}),
        },
        Update {
            case: "target-parameters-replaced-by-ones-without-the-group",
            created_target: FIFO,
            created_parameters: json!({"SqsQueueParameters": {"MessageGroupId": "orders"}}),
            update: json!({
                "RoleArn": ROLE,
                "TargetParameters": {"InputTemplate": "<$.body>"},
            }),
        },
        Update {
            case: "target-parameters-replaced-by-an-empty-group",
            created_target: FIFO,
            created_parameters: json!({"SqsQueueParameters": {"MessageGroupId": "orders"}}),
            update: json!({
                "RoleArn": ROLE,
                "TargetParameters": {"SqsQueueParameters": {"MessageGroupId": ""}},
            }),
        },
    ];

    for row in rows {
        let router = router();
        let mut extra = json!({});
        if !row.created_parameters.is_null() {
            extra["TargetParameters"] = row.created_parameters.clone();
        }
        let created = create(
            &router,
            row.case,
            create_body(SOURCE_SQS, row.created_target, extra),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {:?}: the fixture pipe must be created, got {created:?}",
            row.case
        );
        tokio::time::sleep(PAST_SETTLE).await;

        let refused = update(&router, row.case, row.update.clone()).await;
        assert_refused(row.case, &refused, MISSING_FIELD, MISSING_MESSAGE);

        let described = describe(&router, row.case).await;
        assert_eq!(
            described.string("Target"),
            row.created_target,
            "case {:?}: a refused update must leave the stored Target as it was, \
             got {described:?}",
            row.case
        );
        assert_eq!(
            described.member("TargetParameters"),
            &reported_target_parameters(&row.created_parameters),
            "case {:?}: a refused update must leave the stored TargetParameters as they \
             were, got {described:?}",
            row.case
        );
    }
}

/// What a read reports for the `TargetParameters` a pipe was configured with: the
/// configuration itself, and the EMPTY object for a pipe configured with none — a read
/// reports the container whether the request mentioned it or not, which is the rule and the
/// table of `tests/all/pipe_reported_configuration.rs`.
fn reported_target_parameters(configured: &Value) -> Value {
    if configured.is_null() {
        return json!({});
    }
    configured.clone()
}

/// The `TargetParameters` member a target of each kind cannot be configured without, as the
/// model names it under the request member that holds it. Source: the members of
/// `PipeTargetParameters` whose own shape declares a `@required` member
/// (`smithy_query(query="shape",shape="PipeTargetKinesisStreamParameters,PipeTargetEcsTaskParameters,PipeTargetBatchJobParameters,PipeTargetRedshiftDataParameters,PipeTargetTimestreamParameters")`).
const KINESIS_FIELD: &str = "TargetParameters.KinesisStreamParameters";
/// See [`KINESIS_FIELD`].
const ECS_FIELD: &str = "TargetParameters.EcsTaskParameters";
/// See [`KINESIS_FIELD`].
const BATCH_FIELD: &str = "TargetParameters.BatchJobParameters";
/// See [`KINESIS_FIELD`].
const REDSHIFT_FIELD: &str = "TargetParameters.RedshiftDataParameters";
/// See [`KINESIS_FIELD`].
const TIMESTREAM_FIELD: &str = "TargetParameters.TimestreamParameters";

/// One row of the required-member table: a target, the parameters the request carries for it,
/// and the member the refusal must name — `None` for a configuration the target's kind
/// admits.
struct Required {
    /// Also the pipe's name, so every row is independent.
    case: &'static str,
    target: &'static str,
    /// The `TargetParameters` the request carries, or `Value::Null` for none at all.
    target_parameters: Value,
    /// The `TargetParameters` member path the refusal names, or `None` for an accepted row.
    missing: Option<&'static str>,
}

/// RULE: a target whose own `TargetParameters` member shape declares a `@required` member has
/// no legal configuration that omits that member, so a write whose `Target` names such a
/// resource and whose `TargetParameters` do not carry it is refused with
/// `ValidationException` (400) — one entry, in the message document and in `fieldList` alike,
/// naming `TargetParameters.<Member>` and stating that a required target parameter is missing
/// — and stores no pipe; a target whose parameters shape requires nothing is accepted with no
/// parameters at all.
///
/// The rows differ along what the rule generalises over: the KIND of target resource (a
/// Kinesis data stream, an Amazon ECS task, a Batch job, a Redshift cluster, a Timestream
/// table — and, on the accepted side, a Lambda function, an EventBridge event bus and a
/// CloudWatch Logs log group), the form the configuration takes (absent altogether, present
/// carrying only another member), and the identity of the resource (name, account, region —
/// none of which the refusal may echo).
#[tokio::test]
async fn a_target_whose_parameters_shape_requires_a_member_is_refused_without_it() {
    let rows = vec![
        Required {
            case: "kinesis-stream-with-no-target-parameters",
            target: "arn:aws:kinesis:us-west-2:000000000000:stream/results",
            target_parameters: Value::Null,
            missing: Some(KINESIS_FIELD),
        },
        Required {
            case: "kinesis-stream-with-only-an-input-template",
            target: "arn:aws:kinesis:us-west-2:000000000000:stream/results",
            target_parameters: json!({"InputTemplate": "<$.body>"}),
            missing: Some(KINESIS_FIELD),
        },
        Required {
            // Another account, another region, another stream name: the refusal states the
            // same member path and the same sentence, because neither comes from the request.
            case: "another-accounts-kinesis-stream-in-another-region",
            target: "arn:aws:kinesis:eu-west-1:111122223333:stream/eu-results",
            target_parameters: Value::Null,
            missing: Some(KINESIS_FIELD),
        },
        Required {
            case: "ecs-task-with-no-target-parameters",
            target: "arn:aws:ecs:us-west-2:000000000000:cluster/orders",
            target_parameters: Value::Null,
            missing: Some(ECS_FIELD),
        },
        Required {
            case: "batch-job-with-no-target-parameters",
            target: "arn:aws:batch:us-west-2:000000000000:job-queue/orders",
            target_parameters: Value::Null,
            missing: Some(BATCH_FIELD),
        },
        Required {
            case: "redshift-cluster-with-no-target-parameters",
            target: "arn:aws:redshift:us-west-2:000000000000:cluster:orders",
            target_parameters: Value::Null,
            missing: Some(REDSHIFT_FIELD),
        },
        Required {
            case: "timestream-table-with-no-target-parameters",
            target: "arn:aws:timestream:us-west-2:000000000000:database/orders/table/events",
            target_parameters: Value::Null,
            missing: Some(TIMESTREAM_FIELD),
        },
        Required {
            case: "kinesis-stream-with-a-partition-key",
            target: "arn:aws:kinesis:us-west-2:000000000000:stream/results",
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "orders"},
            }),
            missing: None,
        },
        Required {
            case: "kinesis-stream-with-a-partition-key-and-a-template",
            target: "arn:aws:kinesis:us-west-2:000000000000:stream/results",
            target_parameters: json!({
                "InputTemplate": "<$.body>",
                "KinesisStreamParameters": {"PartitionKey": "$.body.tenant"},
            }),
            missing: None,
        },
        Required {
            case: "function-target-requires-no-parameters",
            target: "arn:aws:lambda:us-west-2:000000000000:function:handler",
            target_parameters: Value::Null,
            missing: None,
        },
        Required {
            case: "event-bus-target-requires-no-parameters",
            target: "arn:aws:events:us-west-2:000000000000:event-bus/default",
            target_parameters: Value::Null,
            missing: None,
        },
        Required {
            case: "log-group-target-requires-no-parameters",
            target: "arn:aws:logs:us-west-2:000000000000:log-group:/aws/pipes/demo",
            target_parameters: Value::Null,
            missing: None,
        },
    ];

    for row in rows {
        let router = router();
        let mut extra = json!({});
        if !row.target_parameters.is_null() {
            extra["TargetParameters"] = row.target_parameters.clone();
        }
        let created = create(&router, row.case, create_body(SOURCE_SQS, row.target, extra)).await;

        let Some(missing) = row.missing else {
            assert_eq!(
                created.status, 200,
                "case {:?}: this configuration must be accepted, got {created:?}",
                row.case
            );
            let described = describe(&router, row.case).await;
            assert_eq!(
                described.member("TargetParameters"),
                &reported_target_parameters(&row.target_parameters),
                "case {:?}: the accepted pipe must read back its target parameters, \
                 got {described:?}",
                row.case
            );
            continue;
        };

        assert_refused(row.case, &created, missing, MISSING_MESSAGE);
        let described = describe(&router, row.case).await;
        assert_eq!(
            described.status, 404,
            "case {:?}: a refused CreatePipe must have stored no pipe, got {described:?}",
            row.case
        );
    }
}

/// One row of the dynamic-path table: the target parameters the request carries and the leaf
/// member the refusal must name, or `None` for a configuration that is accepted.
struct Path {
    /// Also the pipe's name.
    case: &'static str,
    target: &'static str,
    target_parameters: Value,
    /// The leaf member the refusal names and the path it echoes, or `None` when the write is
    /// accepted.
    refused: Option<(&'static str, &'static str)>,
}

/// The sentence a target parameter written as a JSON path that is not one is refused with:
/// fixed text around the submitted path, which is the only part taken from the request.
fn invalid_path_message(path: &str) -> String {
    format!("Invalid JSON path {path} provided in the service target parameters.")
}

/// RULE: a target parameter whose value is written as a JSON path into the event (it begins
/// `$.`) is read as such a path and resolved against every event the pipe delivers, so it has
/// to take the form the model states for a path-valued target parameter (`JsonPath`'s own
/// `@pattern`); one that does not is refused with `ValidationException` (400) whose single
/// entry — message document and `fieldList` alike — names the LEAF member that carried it and
/// echoes the submitted path in the service's invalid-JSON-path sentence, and no pipe is
/// stored. A value that is not written as a path at all is a literal value and is stored
/// verbatim.
///
/// The rows differ along what the rule generalises over: WHICH path-valued target parameter
/// carries it (a stream's `PartitionKey`, a FIFO queue's `MessageGroupId`, an event bus's
/// `Source`), what makes the text no path (a bracket that never closes beside an empty member
/// name, a descendant segment, a quoted name selector, a path naming no member at all), and
/// the forms that ARE paths (a member, a member of a member, an indexed element, a wildcard
/// element) beside a literal value that merely contains a dollar.
#[tokio::test]
async fn a_target_parameter_written_as_a_json_path_that_is_not_one_is_refused() {
    const STREAM: &str = "arn:aws:kinesis:us-west-2:000000000000:stream/results";
    const FIFO: &str = "arn:aws:sqs:us-west-2:000000000000:results.fifo";
    const BUS: &str = "arn:aws:events:us-west-2:000000000000:event-bus/default";
    let rows = vec![
        Path {
            case: "a-partition-key-path-that-does-not-parse",
            target: STREAM,
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "$.body.order..id["},
            }),
            refused: Some(("PartitionKey", "$.body.order..id[")),
        },
        Path {
            case: "a-partition-key-path-naming-no-member",
            target: STREAM,
            target_parameters: json!({"KinesisStreamParameters": {"PartitionKey": "$."}}),
            refused: Some(("PartitionKey", "$.")),
        },
        Path {
            case: "a-partition-key-path-with-a-quoted-name-selector",
            target: STREAM,
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "$.body['tenant']"},
            }),
            refused: Some(("PartitionKey", "$.body['tenant']")),
        },
        Path {
            case: "a-message-group-path-with-a-descendant-segment",
            target: FIFO,
            target_parameters: json!({"SqsQueueParameters": {"MessageGroupId": "$..group"}}),
            refused: Some(("MessageGroupId", "$..group")),
        },
        Path {
            case: "an-event-bus-source-path-that-does-not-parse",
            target: BUS,
            target_parameters: json!({
                "EventBridgeEventBusParameters": {"Source": "$.body.tenant[", "DetailType": "x"},
            }),
            refused: Some(("Source", "$.body.tenant[")),
        },
        Path {
            case: "a-partition-key-path-naming-a-member",
            target: STREAM,
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "$.body.order.id"},
            }),
            refused: None,
        },
        Path {
            case: "a-partition-key-path-naming-an-indexed-element",
            target: STREAM,
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "$.body.items[0].sku"},
            }),
            refused: None,
        },
        Path {
            case: "a-partition-key-path-naming-every-element",
            target: STREAM,
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "$.body.items[*]"},
            }),
            refused: None,
        },
        Path {
            case: "a-literal-partition-key",
            target: STREAM,
            target_parameters: json!({
                "KinesisStreamParameters": {"PartitionKey": "orders-$-2026"},
            }),
            refused: None,
        },
        Path {
            case: "a-message-group-path-naming-a-member",
            target: FIFO,
            target_parameters: json!({"SqsQueueParameters": {"MessageGroupId": "$.body.group"}}),
            refused: None,
        },
    ];

    for row in rows {
        let router = router();
        let created = create(
            &router,
            row.case,
            create_body(
                SOURCE_SQS,
                row.target,
                json!({"TargetParameters": row.target_parameters.clone()}),
            ),
        )
        .await;

        let Some((member, path)) = row.refused else {
            assert_eq!(
                created.status, 200,
                "case {:?}: this configuration must be accepted, got {created:?}",
                row.case
            );
            let described = describe(&router, row.case).await;
            assert_eq!(
                described.member("TargetParameters"),
                &row.target_parameters,
                "case {:?}: the accepted pipe must read back its target parameters \
                 verbatim, got {described:?}",
                row.case
            );
            continue;
        };

        assert_refused(row.case, &created, member, &invalid_path_message(path));
        let described = describe(&router, row.case).await;
        assert_eq!(
            described.status, 404,
            "case {:?}: a refused CreatePipe must have stored no pipe, got {described:?}",
            row.case
        );
    }
}

/// RULE: both rules above are checked against what an UPDATE would leave the pipe with, so
/// each refusal reads identically on that write and a refused update stores nothing.
///
/// The rows differ along which rule the update would break (the target's required member, the
/// form of a path-valued parameter) and along how it would break it (moving the pipe to a
/// target of another kind, replacing the stored target parameters — the update replaces that
/// object as a whole).
#[tokio::test]
async fn an_update_into_a_target_configuration_the_rules_refuse_is_refused() {
    const STREAM: &str = "arn:aws:kinesis:us-west-2:000000000000:stream/results";
    const STANDARD: &str = "arn:aws:sqs:us-west-2:000000000000:results";
    let key = json!({"KinesisStreamParameters": {"PartitionKey": "orders"}});
    // (case, the target the pipe is created with, the parameters it is created with, the
    // update, the field the refusal names, the sentence it states)
    let rows: Vec<(&str, &str, Value, Value, &str, String)> = vec![
        (
            "moved-to-a-stream-target-with-no-partition-key",
            STANDARD,
            Value::Null,
            json!({"RoleArn": ROLE, "Target": STREAM}),
            KINESIS_FIELD,
            MISSING_MESSAGE.to_string(),
        ),
        (
            "stream-parameters-replaced-by-ones-without-the-key",
            STREAM,
            key.clone(),
            json!({"RoleArn": ROLE, "TargetParameters": {"InputTemplate": "<$.body>"}}),
            KINESIS_FIELD,
            MISSING_MESSAGE.to_string(),
        ),
        (
            "stream-parameters-replaced-by-a-path-that-does-not-parse",
            STREAM,
            key.clone(),
            json!({
                "RoleArn": ROLE,
                "TargetParameters": {"KinesisStreamParameters": {"PartitionKey": "$.body..id"}},
            }),
            "PartitionKey",
            invalid_path_message("$.body..id"),
        ),
    ];

    for (case, created_target, created_parameters, body, field, message) in rows {
        let router = router();
        let mut extra = json!({});
        if !created_parameters.is_null() {
            extra["TargetParameters"] = created_parameters.clone();
        }
        let created = create(&router, case, create_body(SOURCE_SQS, created_target, extra)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the fixture pipe must be created, got {created:?}"
        );
        tokio::time::sleep(PAST_SETTLE).await;

        let refused = update(&router, case, body).await;
        assert_refused(case, &refused, field, &message);

        let described = describe(&router, case).await;
        assert_eq!(
            described.string("Target"),
            created_target,
            "case {case:?}: a refused update must leave the stored Target as it was, \
             got {described:?}"
        );
        assert_eq!(
            described.member("TargetParameters"),
            &reported_target_parameters(&created_parameters),
            "case {case:?}: a refused update must leave the stored TargetParameters as they \
             were, got {described:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! How this service states a LIST member its own modelled `@length` minimum refuses, end to
//! end over the wire, for the request that carried NO element in it.
//!
//! RULE: a clause about a collection member's own `@length` quotes the collection the request
//! carried, rendered as the kind of collection it is — a list between brackets, so a list
//! carrying no element is quoted as `[]` — at that member's wire path, beside the bound the
//! model declares. Which HALF a clause states follows the MEMBER (the few members this front
//! door withholds a value for state none, and are the contrast rows of
//! [`crate::constraint_refusal_wording`]), never the element count, the kind of element or
//! the operation that carried the list.
//!
//! The rows below span EVERY list member of this service that declares a `@length` minimum
//! and whose clause states a value — the two the report was derived from (a batch of records
//! and a shard-level metric list) beside the queue and channel members no report cited. They
//! differ along what the rule generalises over: what the elements are (structures, strings,
//! enumerated values), which member carries the list, which operation carries it, and how far
//! the member's companion maximum sits from the minimum it broke (7, 10, 50, 500, 10000).
//!
//! Two cases stand beside that table: a list AT the same minimum, where one element satisfies
//! the bound so no clause about the member reaches the caller whatever the operation then
//! answers, and an empty list beside a SECOND broken member, where how many violations one
//! request held decides only the envelope and not which half a clause carries.
//!
//! Every case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>` through `MultiServiceRouter::dispatch`), so the statuses,
//! codes and messages asserted here are the ones a client sees.

use serde_json::{json, Value};

use crate::channel_lifecycle::{role_arn, stream_configuration};
use crate::stream_tags::{error_code, error_message, stream_arn, Emulator, REGION};

/// The error code a constraint refusal of this service answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The `@length` minimum every list member walked here declares
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#<Shape>")` for
/// PutRecordsRequestEntryList len 1..500, MetricsNameList len 1..7, TagKeyList len 1..50,
/// AcknowledgeQueueRecordsRequestEntryList / AcknowledgeDeadLetterQueueRecordsRequestEntryList
/// / UpdateQueueRecordsVisibilityRequestEntryList /
/// UpdateDeadLetterQueueRecordsVisibilityRequestEntryList /
/// RestoreDeadLetterQueueRecordsRequestEntryList len 1..10, QueueStreamConfigurationList and
/// ChannelStreamConfigurationList len 1..10000).
const LIST_MINIMUM: usize = 1;

/// A queue ARN in the form the model's own expression admits
/// (`smithy_query(query="shape",shape="com.amazonaws.kinesis#QueueARN")`), so a queue
/// operation's refusal holds exactly the clause its case is about.
fn queue_arn(name: &str) -> String {
    format!(
        "arn:aws:kinesis:{REGION}:{}:queue/{name}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// AWS's envelope around the one clause these refusals carry.
fn envelope(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause a list-length violation earns: the list as submitted, the member's wire path,
/// and the requirement in the framework's own words.
fn clause(rendered: &str, path: &str, minimum: usize) -> String {
    format!(
        "Value '{rendered}' at '{path}' failed to satisfy constraint: Member must have length \
         greater than or equal to {minimum}"
    )
}

/// One case: its name, the operation it drives, a request for that operation that is valid
/// APART from the list member the case is about, that member's wire path, and the element the
/// contrast row puts in that same member.
struct Row {
    case: &'static str,
    operation: &'static str,
    /// The request body with the member carrying an EMPTY list.
    empty: Value,
    /// The member's path as the validating walk spells it, in lowerCamel.
    path: &'static str,
    /// The same request with ONE element in that member, which is the member's declared
    /// minimum.
    at_minimum: Value,
}

/// Every list member of this service that declares a `@length` minimum and whose clause
/// states a value, each with the request that carries it empty and the request that carries
/// one element.
fn rows() -> Vec<Row> {
    let stream = "empty-list-member";
    let resource = stream_arn(REGION, stream);
    let source = stream_arn(REGION, "empty-list-source");
    let handle = "receipt-handle-1";
    vec![
        Row {
            // The recorded case: a batch of records, whose elements are STRUCTURES.
            case: "an empty batch of records",
            operation: "PutRecords",
            empty: json!({ "StreamName": stream, "Records": [] }),
            path: "records",
            at_minimum: json!({
                "StreamName": stream,
                "Records": [{
                    "PartitionKey": "pk-1",
                    "Data": aws_smithy_types::base64::encode(vec![b'x'; 1]),
                }],
            }),
        },
        Row {
            // The other recorded case: a list of ENUMERATED values.
            case: "an empty metric list on the drop",
            operation: "DisableEnhancedMonitoring",
            empty: json!({ "StreamName": stream, "ShardLevelMetrics": [] }),
            path: "shardLevelMetrics",
            at_minimum: json!({ "StreamName": stream, "ShardLevelMetrics": ["IncomingBytes"] }),
        },
        Row {
            case: "an empty metric list on the add",
            operation: "EnableEnhancedMonitoring",
            empty: json!({ "StreamName": stream, "ShardLevelMetrics": [] }),
            path: "shardLevelMetrics",
            at_minimum: json!({ "StreamName": stream, "ShardLevelMetrics": ["IncomingRecords"] }),
        },
        Row {
            // A list of STRINGS.
            case: "an empty tag-key list",
            operation: "RemoveTagsFromStream",
            empty: json!({ "StreamName": stream, "TagKeys": [] }),
            path: "tagKeys",
            at_minimum: json!({ "StreamName": stream, "TagKeys": ["Owner"] }),
        },
        Row {
            case: "an empty tag-key list on the resource family",
            operation: "UntagResource",
            empty: json!({ "ResourceARN": resource.clone(), "TagKeys": [] }),
            path: "tagKeys",
            at_minimum: json!({ "ResourceARN": resource.clone(), "TagKeys": ["Owner"] }),
        },
        Row {
            case: "an empty queue acknowledgement batch",
            operation: "AcknowledgeQueueRecords",
            empty: json!({ "QueueARN": queue_arn(stream), "Entries": [] }),
            path: "entries",
            at_minimum: json!({
                "QueueARN": queue_arn(stream),
                "Entries": [{ "ReceiptHandle": handle }],
            }),
        },
        Row {
            case: "an empty dead-letter acknowledgement batch",
            operation: "AcknowledgeDeadLetterQueueRecords",
            empty: json!({ "QueueARN": queue_arn(stream), "Entries": [] }),
            path: "entries",
            at_minimum: json!({
                "QueueARN": queue_arn(stream),
                "Entries": [{ "ReceiptHandle": handle }],
            }),
        },
        Row {
            case: "an empty queue visibility batch",
            operation: "UpdateQueueRecordsVisibility",
            empty: json!({ "QueueARN": queue_arn(stream), "Entries": [] }),
            path: "entries",
            at_minimum: json!({
                "QueueARN": queue_arn(stream),
                "Entries": [{ "ReceiptHandle": handle, "VisibilityTimeoutSeconds": 30 }],
            }),
        },
        Row {
            case: "an empty dead-letter visibility batch",
            operation: "UpdateDeadLetterQueueRecordsVisibility",
            empty: json!({ "QueueARN": queue_arn(stream), "Entries": [] }),
            path: "entries",
            at_minimum: json!({
                "QueueARN": queue_arn(stream),
                "Entries": [{ "ReceiptHandle": handle, "VisibilityTimeoutSeconds": 0 }],
            }),
        },
        Row {
            case: "an empty dead-letter restore batch",
            operation: "RestoreDeadLetterQueueRecords",
            empty: json!({ "QueueARN": queue_arn(stream), "Entries": [] }),
            path: "entries",
            at_minimum: json!({
                "QueueARN": queue_arn(stream),
                "Entries": [{ "ReceiptHandle": handle }],
            }),
        },
        Row {
            case: "an empty queue stream-configuration list",
            operation: "CreateQueue",
            empty: json!({ "QueueName": stream, "StreamConfigurationList": [] }),
            path: "streamConfigurationList",
            at_minimum: json!({
                "QueueName": stream,
                "StreamConfigurationList": [{ "StreamARN": source.clone() }],
            }),
        },
        Row {
            case: "an empty channel stream-configuration list",
            operation: "CreateChannel",
            empty: json!({
                "ChannelName": stream,
                "ServiceExecutionRoleARN": role_arn("channel-delivery"),
                "StreamConfigurationList": [],
            }),
            path: "streamConfigurationList",
            at_minimum: json!({
                "ChannelName": stream,
                "ServiceExecutionRoleARN": role_arn("channel-delivery"),
                "StreamConfigurationList": [stream_configuration(&source, "JSON", None)],
            }),
        },
    ]
}

/// A list member the request carried NO element in is refused with that empty list QUOTED at
/// the member's own path, over every list member of this service that declares a `@length`
/// minimum and states a value.
#[tokio::test]
async fn an_empty_list_member_is_quoted_as_the_empty_list_it_is() {
    let emulator = Emulator::new();

    for row in rows() {
        let (status, response) = emulator.call(row.operation, &row.empty).await;
        assert_eq!(
            status, 400,
            "case {}: expected the constraint refusal, got {status} with body {response}",
            row.case
        );
        let code = error_code(&response);
        assert_eq!(
            code, VALIDATION_EXCEPTION,
            "case {}: expected {VALIDATION_EXCEPTION}, got {code:?} in {response}",
            row.case
        );
        let expected = envelope(&clause("[]", row.path, LIST_MINIMUM));
        let message = error_message(&response);
        assert_eq!(
            message, expected,
            "case {}: expected the empty list quoted as {expected:?}, got {message:?}",
            row.case
        );
    }
}

/// The empty list is quoted the same way in a refusal holding SEVERAL clauses: how many
/// violations one request broke decides the envelope AWS states them in, never which half a
/// clause carries.
#[tokio::test]
async fn an_empty_list_member_is_quoted_beside_another_clause() {
    let emulator = Emulator::new();

    // A batch carrying no entry AND a stream ARN outside the expression the model declares
    // for one (`smithy_query(query="shape",shape="com.amazonaws.kinesis#StreamARN")`), so the
    // walk finds two violations in one request.
    let case = "an empty batch beside a malformed stream ARN";
    let (status, response) = emulator
        .call(
            "PutRecords",
            &json!({ "StreamARN": "not-a-stream-arn", "Records": [] }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case {case}: expected the constraint refusal, got {status} with body {response}"
    );
    let code = error_code(&response);
    assert_eq!(
        code, VALIDATION_EXCEPTION,
        "case {case}: expected {VALIDATION_EXCEPTION}, got {code:?} in {response}"
    );
    let message = error_message(&response);
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case {case}: expected AWS's envelope over two clauses, got {message:?}"
    );
    let quoted = clause("[]", "records", LIST_MINIMUM);
    assert!(
        message.contains(&quoted),
        "case {case}: expected the clause {quoted:?}, got {message:?}"
    );
}

/// A list member carrying ONE element is at the minimum the model declares, so no clause about
/// that member reaches the caller whatever the operation then answers: the contrast with the
/// empty list above, on exactly the same requests.
#[tokio::test]
async fn a_list_member_at_its_minimum_earns_no_clause_about_it() {
    let emulator = Emulator::new();

    for row in rows() {
        let (status, response) = emulator.call(row.operation, &row.at_minimum).await;
        let message = if status == 200 {
            String::new()
        } else {
            error_message(&response)
        };
        let unwanted = format!("at '{}' failed to satisfy constraint", row.path);
        assert!(
            !message.contains(&unwanted),
            "case {}: expected no clause about {:?}, got {status} with {message:?}",
            row.case,
            row.path
        );
    }
}

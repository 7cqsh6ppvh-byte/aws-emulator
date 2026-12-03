// SPDX-License-Identifier: CC0-1.0

//! The ORDER this service lists an enum's admissible values in, over the enums the model
//! declares and the members that target them.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a
//! response that is not computed from the shared store cannot pass.
//!
//! RULE: a refusal that states an enum's admissible set states the set AWS publishes for
//! that enum, in the order AWS states it — the values its own validator lists, which for
//! most of this service's enums is neither the model's declaration order nor the ascending
//! order of the values — and, for an enum with nothing of its own published, in the
//! ascending order of the values. The set belongs to the ENUM, so one enum reads the same
//! way under every member and operation carrying it, and in both sentences this service
//! states a set in: the constraint clause of a modelled-constraint refusal, and the
//! `Valid values are: [...]` catalogue a policy-document attribute is held to.
//!
//! The tables below span what the rule generalises over: which enum, whether a set of its
//! own is published for it, how many values it declares, how those values are spelled
//! (SCREAMING_SNAKE, mixed case, lower case, dotted), which operation and member carries
//! it, whether that member is a scalar, a list element or a member of a nested structure,
//! which refusal error the operation answers with, which out-of-set value the request
//! sends, and which of the two refusal sentences states the set.

use serde_json::{json, Value};

use crate::account_policies::put_body;
use crate::harness::{error_code, Logs, REGION};

/// `cloudwatchlogs#Distribution` as this service states it: the published order, the
/// random grouping first. Source: `smithy_query(query="shape", shape="Distribution")` —
/// declared `Random`, `ByLogStream`, and documented as "The method used to distribute log
/// data to the destination, which can be either random or grouped by log stream".
const DISTRIBUTION_SET: &str = "Random, ByLogStream";

/// `cloudwatchlogs#StorageTier`, which publishes no order of its own, so it is stated in
/// the ascending order of its values. Source:
/// `smithy_query(query="shape", shape="StorageTier")` — declared `STANDARD`,
/// `INTELLIGENT_TIERING`.
const STORAGE_TIER_SET: &str = "INTELLIGENT_TIERING, STANDARD";

/// `cloudwatchlogs#LogGroupClass` as this service states it: the published set, four values
/// in neither the declared nor the sorted order. Source:
/// `smithy_query(query="shape", shape="LogGroupClass")` — declared `STANDARD`,
/// `INFREQUENT_ACCESS`, `DELIVERY`, `ESSENTIALS`.
const LOG_GROUP_CLASS_SET: &str = "ESSENTIALS, INFREQUENT_ACCESS, DELIVERY, STANDARD";

/// `cloudwatchlogs#ExportTaskStatusCode` as this service states it: six values, published
/// in an order that is neither the declared nor the sorted one. Source:
/// `smithy_query(query="shape", shape="ExportTaskStatusCode")` — declared `CANCELLED`,
/// `COMPLETED`, `FAILED`, `PENDING`, `PENDING_CANCEL`, `RUNNING`.
const EXPORT_TASK_STATUS_SET: &str = "PENDING_CANCEL, COMPLETED, CANCELLED, PENDING, FAILED, RUNNING";

/// `cloudwatchlogs#ScheduledQueryState` as this service states it: the published set, which
/// here IS the model's declaration order and is not the sorted one. Source:
/// `smithy_query(query="shape", shape="ScheduledQueryState")` — declared `ENABLED`,
/// `DISABLED`.
const SCHEDULED_QUERY_STATE_SET: &str = "ENABLED, DISABLED";

/// `cloudwatchlogs#OutputFormat` as this service states it: five lower-case values in the
/// published order. Source: `smithy_query(query="shape", shape="OutputFormat")` — declared
/// `json`, `plain`, `w3c`, `raw`, `parquet`.
const OUTPUT_FORMAT_SET: &str = "w3c, raw, json, plain, parquet";

/// `cloudwatchlogs#SuppressionState` as this service states it. Source:
/// `smithy_query(query="shape", shape="SuppressionState")` — declared `SUPPRESSED`,
/// `UNSUPPRESSED`.
const SUPPRESSION_STATE_SET: &str = "UNSUPPRESSED, SUPPRESSED";

/// `cloudwatchlogs#OCSFVersion` as this service states it: dotted values, the later schema
/// version first. Source: `smithy_query(query="shape", shape="OCSFVersion")` — declared
/// `V1.1`, `V1.5`.
const OCSF_VERSION_SET: &str = "V1.5, V1.1";

/// `cloudwatchlogs#IndexCategory` as this service states it. Source:
/// `smithy_query(query="shape", shape="IndexCategory")` — declared `DEFAULT`, `CUSTOM`,
/// `AUTO`, `INACTIVE`.
const INDEX_CATEGORY_SET: &str = "DEFAULT, INACTIVE, AUTO, CUSTOM";

/// `cloudwatchlogs#ExecutionStatus` as this service states it: five mixed-case values.
/// Source: `smithy_query(query="shape", shape="ExecutionStatus")` — declared `Running`,
/// `InvalidQuery`, `Complete`, `Failed`, `Timeout`.
const EXECUTION_STATUS_SET: &str = "Timeout, InvalidQuery, Complete, Failed, Running";

/// `cloudwatchlogs#ImportStatus` as this service states it. Source:
/// `smithy_query(query="shape", shape="ImportStatus")` — declared `IN_PROGRESS`,
/// `CANCELLED`, `COMPLETED`, `FAILED`.
const IMPORT_STATUS_SET: &str = "IN_PROGRESS, COMPLETED, CANCELLED, FAILED";

/// `cloudwatchlogs#EvaluationFrequency` as this service states it: the ONE published set
/// that is NARROWER than the model's declaration — AWS states five frequencies and not the
/// one-minute value. Source: `smithy_query(query="shape", shape="EvaluationFrequency")` —
/// declared `ONE_MIN`, `FIVE_MIN`, `TEN_MIN`, `FIFTEEN_MIN`, `THIRTY_MIN`, `ONE_HOUR`.
const EVALUATION_FREQUENCY_SET: &str = "FIVE_MIN, FIFTEEN_MIN, TEN_MIN, THIRTY_MIN, ONE_HOUR";

/// `cloudwatchlogs#ListAggregateLogGroupSummariesGroupBy`, no published order of its own.
/// Source: `smithy_query(query="shape", shape="ListAggregateLogGroupSummariesGroupBy")` —
/// declared `DATA_SOURCE_NAME_TYPE_AND_FORMAT`, `DATA_SOURCE_NAME_AND_TYPE`.
const GROUP_BY_SET: &str = "DATA_SOURCE_NAME_AND_TYPE, DATA_SOURCE_NAME_TYPE_AND_FORMAT";

/// `cloudwatchlogs#OrderBy` as this service states it: the published order, the stream-name
/// value first. Source: `smithy_query(query="shape", shape="OrderBy")` — declared
/// `LogStreamName`, `LastEventTime` — and the documentation of
/// `DescribeLogStreams$orderBy`, which states them in the same order ("If the value is
/// LogStreamName, the results are ordered by log stream name. If the value is
/// LastEventTime, the results are ordered by the event time").
const ORDER_BY_SET: &str = "LogStreamName, LastEventTime";

/// The log group every row that needs one names.
const GROUP: &str = "enum-value-set-order";

/// A destination `PutSubscriptionFilter` documents, in another account's namespace: a
/// Lambda function, which needs no `roleArn`.
fn destination_arn() -> String {
    format!("arn:aws:lambda:{REGION}:123456789012:function:log-consumer")
}

/// A `PutSubscriptionFilter` body whose every other member is within its modelled
/// constraints, so the `distribution` it names is the only thing that can be refused.
fn put_filter_body(distribution: &str) -> Value {
    json!({
        "logGroupName": GROUP,
        "filterName": "ordered-set",
        "filterPattern": "",
        "destinationArn": destination_arn(),
        "distribution": distribution,
    })
}

/// One refusal row: the request, the member whose value was outside its enum, the refusal
/// error the operation answers with, and the admissible set the clause must state.
struct Case {
    name: &'static str,
    operation: &'static str,
    body: Value,
    member: &'static str,
    code: &'static str,
    value_set: &'static str,
}

/// The refusal error of an operation that declares `InvalidParameterException`, which is
/// all but the newer families. Source: the crate root's `OPERATIONS.md`, each operation's
/// error set.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The refusal error of the delivery and scheduled-query families, which declare
/// `ValidationException` and no `InvalidParameterException`.
const VALIDATION: &str = "ValidationException";

/// An execution role a scheduled query's create names, inside the modelled bound on the
/// member, so the `state` it names is the only thing that can be refused.
fn execution_role_arn() -> String {
    "arn:aws:iam::123456789012:role/scheduled-query".to_string()
}

/// A `CreateScheduledQuery` body whose every other member is within its modelled
/// constraints.
fn create_scheduled_query_body(state: &str) -> Value {
    json!({
        "name": "ordered-set-query",
        "queryLanguage": "CWLI",
        "queryString": "fields @message",
        "scheduleExpression": "rate(1 hour)",
        "executionRoleArn": execution_role_arn(),
        "state": state,
    })
}

/// The log group ARN an anomaly detector's create watches, inside the modelled pattern on
/// the member.
fn group_arn() -> String {
    format!("arn:aws:logs:{REGION}:123456789012:log-group:{GROUP}")
}

/// The rows: enums a set of their own is published for and enums where none is, two to six
/// values, SCREAMING_SNAKE, mixed-case, lower-case and dotted values, both refusal errors,
/// eleven operations, and out-of-set values of different forms (an unknown word, a declared
/// value in the wrong case, the empty string).
fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "PutSubscriptionFilter distribution naming an unknown grouping",
            operation: "PutSubscriptionFilter",
            body: put_filter_body("ByShard"),
            member: "distribution",
            code: INVALID_PARAMETER,
            value_set: DISTRIBUTION_SET,
        },
        Case {
            name: "PutSubscriptionFilter distribution naming a declared value in lower case",
            operation: "PutSubscriptionFilter",
            body: put_filter_body("random"),
            member: "distribution",
            code: INVALID_PARAMETER,
            value_set: DISTRIBUTION_SET,
        },
        Case {
            name: "PutSubscriptionFilter distribution naming the empty string",
            operation: "PutSubscriptionFilter",
            body: put_filter_body(""),
            member: "distribution",
            code: INVALID_PARAMETER,
            value_set: DISTRIBUTION_SET,
        },
        Case {
            name: "PutStorageTierPolicy storageTier outside its enum",
            operation: "PutStorageTierPolicy",
            body: json!({"storageTier": "GLACIER"}),
            member: "storageTier",
            code: INVALID_PARAMETER,
            value_set: STORAGE_TIER_SET,
        },
        Case {
            name: "CreateLogGroup logGroupClass outside its enum",
            operation: "CreateLogGroup",
            body: json!({"logGroupName": "a-class-of-its-own", "logGroupClass": "NOT_A_CLASS"}),
            member: "logGroupClass",
            code: INVALID_PARAMETER,
            value_set: LOG_GROUP_CLASS_SET,
        },
        Case {
            name: "ListAggregateLogGroupSummaries groupBy outside its enum",
            operation: "ListAggregateLogGroupSummaries",
            body: json!({"groupBy": "DATA_SOURCE"}),
            member: "groupBy",
            code: INVALID_PARAMETER,
            value_set: GROUP_BY_SET,
        },
        Case {
            name: "DescribeLogStreams orderBy outside its enum",
            operation: "DescribeLogStreams",
            body: json!({"logGroupName": GROUP, "orderBy": "CreationTime"}),
            member: "orderBy",
            code: INVALID_PARAMETER,
            value_set: ORDER_BY_SET,
        },
        Case {
            name: "DescribeExportTasks statusCode outside its enum",
            operation: "DescribeExportTasks",
            body: json!({"statusCode": "NOT_A_STATUS"}),
            member: "statusCode",
            code: INVALID_PARAMETER,
            value_set: EXPORT_TASK_STATUS_SET,
        },
        Case {
            name: "DescribeExportTasks statusCode naming a declared value in lower case",
            operation: "DescribeExportTasks",
            body: json!({"statusCode": "running"}),
            member: "statusCode",
            code: INVALID_PARAMETER,
            value_set: EXPORT_TASK_STATUS_SET,
        },
        Case {
            name: "CreateScheduledQuery state outside its enum",
            operation: "CreateScheduledQuery",
            body: create_scheduled_query_body("PAUSED"),
            member: "state",
            code: VALIDATION,
            value_set: SCHEDULED_QUERY_STATE_SET,
        },
        Case {
            name: "CreateScheduledQuery state naming the empty string",
            operation: "CreateScheduledQuery",
            body: create_scheduled_query_body(""),
            member: "state",
            code: VALIDATION,
            value_set: SCHEDULED_QUERY_STATE_SET,
        },
        Case {
            name: "PutDeliveryDestination outputFormat outside its enum",
            operation: "PutDeliveryDestination",
            body: json!({"name": "ordered-set-dest", "outputFormat": "csv"}),
            member: "outputFormat",
            code: VALIDATION,
            value_set: OUTPUT_FORMAT_SET,
        },
        Case {
            name: "PutDeliveryDestination outputFormat naming a declared value in upper case",
            operation: "PutDeliveryDestination",
            body: json!({"name": "ordered-set-dest", "outputFormat": "JSON"}),
            member: "outputFormat",
            code: VALIDATION,
            value_set: OUTPUT_FORMAT_SET,
        },
        Case {
            name: "ListAnomalies suppressionState outside its enum",
            operation: "ListAnomalies",
            body: json!({"suppressionState": "UNSUPPRESSED_FOREVER"}),
            member: "suppressionState",
            code: INVALID_PARAMETER,
            value_set: SUPPRESSION_STATE_SET,
        },
        Case {
            name: "CreateLogAnomalyDetector evaluationFrequency outside its enum",
            operation: "CreateLogAnomalyDetector",
            body: json!({
                "logGroupArnList": [group_arn()],
                "evaluationFrequency": "TWO_MIN",
            }),
            member: "evaluationFrequency",
            code: INVALID_PARAMETER,
            value_set: EVALUATION_FREQUENCY_SET,
        },
    ]
}

/// The clause a value outside an enum is refused with states the admissible set as the one
/// set and order this service lists that enum's values in, for every enum and every member
/// carrying one.
#[tokio::test]
async fn an_enum_clause_states_the_set_in_the_order_the_service_publishes() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    for case in cases() {
        let Case {
            name,
            operation,
            body,
            member,
            code: expected_code,
            value_set,
        } = case;
        let expected = format!(
            "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
             Member must satisfy enum value set: [{value_set}]"
        );
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            code, expected_code,
            "case {name:?}: expected {expected_code:?}, got {code:?}"
        );
        assert_eq!(
            message, expected,
            "case {name:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// One refusal row about an enum reached through a COLLECTION or a nested structure rather
/// than through a scalar member of the request.
struct NestedCase {
    name: &'static str,
    operation: &'static str,
    body: Value,
    code: &'static str,
    value_set: &'static str,
}

/// The enum set is stated the same published way wherever the enum sits: on an element of a
/// list member, and on a member of a structure nested inside a list member. What the clause
/// names as its SUBJECT there is the collection-rendering rule's own subject
/// ([`crate::validation_message_rendering`]), so these rows assert the requirement half.
#[tokio::test]
async fn a_nested_enum_clause_states_the_same_published_set() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let rows = vec![
        NestedCase {
            name: "DescribeFieldIndexes indexCategories carrying an unknown category",
            operation: "DescribeFieldIndexes",
            body: json!({
                "logGroupIdentifiers": [GROUP],
                "indexCategories": ["NOT_A_CATEGORY"],
            }),
            code: INVALID_PARAMETER,
            value_set: INDEX_CATEGORY_SET,
        },
        NestedCase {
            name: "DescribeFieldIndexes indexCategories carrying a declared value in lower case",
            operation: "DescribeFieldIndexes",
            body: json!({
                "logGroupIdentifiers": [GROUP],
                "indexCategories": ["default"],
            }),
            code: INVALID_PARAMETER,
            value_set: INDEX_CATEGORY_SET,
        },
        NestedCase {
            name: "GetScheduledQueryHistory executionStatuses carrying an unknown status",
            operation: "GetScheduledQueryHistory",
            body: json!({
                "identifier": "ordered-set-query",
                "startTime": 0,
                "endTime": 1,
                "executionStatuses": ["NOT_A_STATUS"],
            }),
            code: VALIDATION,
            value_set: EXECUTION_STATUS_SET,
        },
        NestedCase {
            name: "DescribeImportTaskBatches batchImportStatus carrying an unknown status",
            operation: "DescribeImportTaskBatches",
            body: json!({
                "importId": "ordered-set-import",
                "batchImportStatus": ["NOT_A_STATUS"],
            }),
            code: INVALID_PARAMETER,
            value_set: IMPORT_STATUS_SET,
        },
        NestedCase {
            name: "PutTransformer parseToOCSF ocsfVersion naming an unknown schema version",
            operation: "PutTransformer",
            body: json!({
                "logGroupIdentifier": GROUP,
                "transformerConfig": [{
                    "parseToOCSF": {"eventSource": "CloudTrail", "ocsfVersion": "V9.9"},
                }],
            }),
            code: INVALID_PARAMETER,
            value_set: OCSF_VERSION_SET,
        },
    ];
    for row in rows {
        let NestedCase {
            name,
            operation,
            body,
            code: expected_code,
            value_set,
        } = row;
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            code, expected_code,
            "case {name:?}: expected {expected_code:?}, got {code:?}"
        );
        let clause = format!("Member must satisfy enum value set: [{value_set}]");
        // A clause about one ELEMENT of a list is stated at the LIST member, with the element
        // shape's whole set nested inside `Member must satisfy constraint: [ … ]` — so the
        // requirement these rows assert closes that wrapper rather than the message, while a
        // row whose member is a nested SCALAR closes the message itself. What the clause names
        // as its subject is the collection-rendering rule's own
        // ([`crate::validation_message_rendering`]); the rule under test here is WHICH values
        // the set lists and in which order, which both forms state once.
        let nested = format!("Member must satisfy constraint: [{clause}]");
        assert!(
            message.starts_with("1 validation error detected: ")
                && (message.ends_with(&clause) || message.ends_with(&nested)),
            "case {name:?}: expected one clause stating {clause:?}, got {message:?}"
        );
    }
}

/// The set a clause states is the set the operation ACCEPTS: every value the refusal lists
/// for `distribution` is admitted by a put and read back on the stored filter, and the
/// listing order is the published one rather than the order a client happens to ask in.
#[tokio::test]
async fn every_value_an_enum_clause_lists_is_accepted_and_stored() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    let (_, message) = logs
        .refusal("PutSubscriptionFilter", &put_filter_body("ByShard"))
        .await;
    let listed: Vec<&str> = message
        .split_once("enum value set: [")
        .and_then(|(_, tail)| tail.strip_suffix(']'))
        .unwrap_or_else(|| panic!("case distribution: the clause states a set, got {message:?}"))
        .split(", ")
        .collect();
    assert_eq!(
        listed,
        DISTRIBUTION_SET.split(", ").collect::<Vec<&str>>(),
        "case distribution: expected the published order, got {listed:?}"
    );
    // Asking in the reverse of the published order changes nothing about how the set is
    // stated: the order is the enum's, not the request's.
    for distribution in listed.iter().rev() {
        logs.ok("PutSubscriptionFilter", &put_filter_body(distribution))
            .await;
        let filters = logs
            .ok(
                "DescribeSubscriptionFilters",
                &json!({"logGroupName": GROUP, "filterNamePrefix": "ordered-set"}),
            )
            .await;
        let stored = filters
            .get("subscriptionFilters")
            .and_then(Value::as_array)
            .and_then(|filters| filters.first().cloned())
            .unwrap_or_else(|| {
                panic!("case distribution {distribution}: the filter is reported, got {filters}")
            });
        let actual = stored.get("distribution").and_then(Value::as_str);
        assert_eq!(
            actual,
            Some(*distribution),
            "case distribution {distribution}: expected it stored, got {stored}"
        );
    }
}

/// The other sentence a set is stated in reads the same way: the catalogue a
/// policy-document attribute outside its enum is refused with lists the same enum's values
/// in the same published order.
#[tokio::test]
async fn a_policy_document_catalogue_lists_the_same_published_order() {
    let logs = Logs::new();
    let expected = format!("Invalid Distribution value. Valid values are: [{DISTRIBUTION_SET}]");
    // (case, the value the document's `Distribution` attribute carries)
    let rows = [
        ("an unknown grouping", "ByShard"),
        ("a declared value in lower case", "random"),
        ("the empty string", ""),
    ];
    for (case, distribution) in rows {
        let document = json!({
            "DestinationArn": destination_arn(),
            "FilterPattern": "",
            "Distribution": distribution,
        })
        .to_string();
        let (status, parsed) = logs
            .call(
                "PutAccountPolicy",
                &put_body(
                    "ordered-set-policy",
                    "SUBSCRIPTION_FILTER_POLICY",
                    &document,
                    None,
                ),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case}: a document outside the enum is refused, got {status} {parsed}"
        );
        let code = error_code(&parsed);
        assert_eq!(
            code, "InvalidParameterException",
            "case {case}: expected InvalidParameterException, got {code}"
        );
        let message = parsed.get("message").and_then(Value::as_str);
        assert_eq!(
            message,
            Some(expected.as_str()),
            "case {case}: expected {expected:?}, got {message:?}"
        );
    }
}

// SPDX-License-Identifier: CC0-1.0

//! The WHOLE lifecycle of a CloudFormation-declared DynamoDB-Streams estate whose two mappings
//! read from `LATEST` — deploy, arm, drive, REAP THE LOG GROUP, drive again, pause, destroy —
//! as a client diagnosing a stream consumer drives it.
//!
//! RULE under test: **an event source mapping on a table's stream whose `StartingPosition` is
//! `LATEST` hands its function every record written after the mapping was created, for as long
//! as the mapping reports a polling `State`, and each run's own output lands in the function's
//! default log group (`/aws/lambda/<function name>`) — however many times that group has been
//! DELETED and re-created in between — so a client that empties the log group between two rounds
//! of writes reads the next round's lines there; `Enabled=false` then takes both mappings to
//! `Disabled`, and the stack's delete settles `DELETE_COMPLETE` after which a resource read of
//! that stack is refused `ValidationError`.**
//!
//! Six crates have to agree for that to hold — CloudFormation deploys the estate and archives
//! the inline handler into the function's deployment package, Amazon DynamoDB holds the streamed
//! tables, DynamoDB Streams serves their shards, IAM holds the execution role the shards are read
//! as, AWS Lambda polls them and RUNS the handler (whose own SDK call publishes its skip counter),
//! and CloudWatch Logs takes what the run printed — so no single-service suite can ask it.
//!
//! What the neighbours own and this suite does not repeat:
//! [`crate::cfn_multi_stream_lambda_logged_lifecycle`] owns the CREATE of a stack wiring several
//! streamed tables to one function and the first delivery through each of them,
//! [`crate::ddb_stream_lambda_processing_failure_lifecycle`] owns the attempts a batch its
//! handler cannot process gets and the teardown of such an estate, and
//! [`crate::cfn_ddb_stream_esm_lambda_pipeline`] owns the handler's own SDK WRITE into a second
//! declared resource. What is pinned HERE is the beat none of them reaches: the estate going on
//! working ACROSS a reaped log group, the reads a diagnosing client takes over that group (the
//! whole group, a time window, a pattern, one stream) and the pause-and-destroy that follows.
//!
//! The rows differ along what the rule generalises over: which of the two declared tables the
//! write is made to (so the function is driven through each of its two mappings) and which change
//! the write makes — an insert, which a `NEW_AND_OLD_IMAGES` stream gives no `OldImage`, and a
//! modification of the same item, which it gives one.
//!
//! Nothing waits a span of its own choosing: every wait looks again for the CONDITION it asserts
//! until that condition holds or one generous deadline passes, and nothing asserts on elapsed
//! time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// Every wire caller and the assembled router come from the suites that own them rather than from
// second copies here, so this suite cannot drift from them.
use crate::cloudformation_apigatewayv2_resources::cloudformation;
use crate::cloudformation_dynamodb_table_in_place_update::{described_table, dynamodb};
use crate::cloudformation_firehose_stream_stabilisation::stack_status;
use crate::cloudformation_provisions_lambda_event_source_mappings::{
    MAPPINGS_URI, MAPPING_STATE_DISABLED, MAPPING_STATE_ENABLED,
};
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::logs_subscription_filter_to_lambda::{lambda, logs, LAMBDA_LOG_GROUP_PREFIX};
use crate::query_wire::{element, opt_element, outputs_of};

/// The terminal `StackStatus` values the rule is stated in
/// (`com.amazonaws.cloudformation#StackStatus`).
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The error code CloudFormation refuses a request about a stack it no longer holds with.
const VALIDATION_ERROR: &str = "ValidationError";

/// The logical ids the template declares its resources under.
const PRIMARY_TABLE: &str = "PrimaryRequestsTable";
const SECONDARY_TABLE: &str = "SecondaryRequestsTable";
const ROLE: &str = "HandlerRole";
const FUNCTION: &str = "StreamHandler";
const PRIMARY_MAPPING: &str = "PrimaryMapping";
const SECONDARY_MAPPING: &str = "SecondaryMapping";

/// The keys the stack publishes the estate's identifiers under.
const FUNCTION_NAME_OUTPUT: &str = "FunctionName";
const LOG_GROUP_OUTPUT: &str = "LogGroup";
const PRIMARY_TABLE_OUTPUT: &str = "PrimaryTableName";
const SECONDARY_TABLE_OUTPUT: &str = "SecondaryTableName";
const PRIMARY_STREAM_OUTPUT: &str = "PrimaryStreamArn";
const SECONDARY_STREAM_OUTPUT: &str = "SecondaryStreamArn";
const PRIMARY_MAPPING_OUTPUT: &str = "PrimaryMappingId";
const SECONDARY_MAPPING_OUTPUT: &str = "SecondaryMappingId";

/// The attribute both tables are keyed by, and the attribute a write changes.
const KEY_ATTRIBUTE: &str = "pk";
const VALUE_ATTRIBUTE: &str = "status";

/// What both tables' streams capture (`StreamViewType`), which is what makes a modification's
/// record carry the item as it was.
const STREAM_VIEW_TYPE: &str = "NEW_AND_OLD_IMAGES";

/// Where both mappings start reading (`EventSourcePosition`: `AT_TIMESTAMP | LATEST |
/// TRIM_HORIZON`), and the two settings the declaration states beside it: `BatchSize` is
/// `@range(min: 1, max: 10000)` and `MaximumRetryAttempts` `@range(min: -1, max: 10000)`.
const STARTING_POSITION: &str = "LATEST";
/// See [`STARTING_POSITION`].
const BATCH_SIZE: u64 = 1;
/// See [`STARTING_POSITION`].
const MAXIMUM_RETRY_ATTEMPTS: i64 = 3;

/// AWS's own published execution-role policy for a function that reads a DynamoDB stream, which
/// grants the stream reads Lambda's poller makes on the function's behalf and the log writes a
/// run's own log is delivered through.
const DYNAMODB_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaDynamoDBExecutionRole";

/// The `python3.x` runtime the declared function asks for.
const RUNTIME: &str = "python3.12";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run needs
/// on any host, because what is under test is the wiring and not how fast an interpreter gets
/// through a handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// How long this suite waits, in all, for the work the clock owes it — the stack settling, each
/// mapping's poller reaching the state it reads in, the delivery of a batch, the log group coming
/// back after it was deleted, and the teardown. One deadline is taken at the start of the test and
/// every wait in it looks again until its condition holds or that instant passes, so a run that
/// will fail is bounded by this span rather than by the sum of its waits.
///
/// A generous WALL-CLOCK deadline rather than a count of reads: the spans the services behind a
/// stack choose take the time they take, so a loaded host cannot decide the outcome, and all the
/// deadline is for is that the wait TERMINATES. Nothing here asserts on elapsed time.
const WAIT: Duration = Duration::from_secs(180);
/// See [`WAIT`].
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// What the handler writes one line per record it was handed under: the change, the item's key,
/// whether the record carried the item as it WAS, and the stream it came from — each taken out of
/// the record itself, so a line can only appear for a record that really reached the function.
const MARKER: &str = "STREAM_RECORD";
/// What a record of an item the table did not hold is marked with, and what a record of a change
/// to one it did is marked with.
const WITHOUT_OLD_IMAGE: &str = "no-old-image";
/// See [`WITHOUT_OLD_IMAGE`].
const WITH_OLD_IMAGE: &str = "with-old-image";

/// The metric namespace the handler publishes its skip counter under, which the stack hands it as
/// an environment variable.
const METRIC_NAMESPACE: &str = "Diagnostics/StreamHandler";

/// The line a run whose own SDK call failed would leave behind, which a run of a function whose
/// role carries the publish grant must not.
const PUBLISH_FAILURE: &str = "Failed to publish skipped records metric";

/// The handler the template archives into the function's deployment package: one line per record,
/// a summary of the batch, and — for a batch it skipped records of — the skip counter published
/// through the SDK the runtime supplies, which is the shape a client instruments a stream
/// consumer in.
const HANDLER: &str = r#"
import logging
import os
from datetime import datetime

import boto3

logger = logging.getLogger()
logger.setLevel(logging.INFO)

CLOUDWATCH = boto3.client("cloudwatch")
NAMESPACE = os.environ["METRIC_NAMESPACE"]


def handler(event, context):
    processed = 0
    skipped = 0
    for record in event["Records"]:
        change = record["dynamodb"]
        key = change["Keys"]["pk"]["S"]
        if "OldImage" in change:
            processed = processed + 1
            images = "with-old-image"
        else:
            skipped = skipped + 1
            images = "no-old-image"
        logger.info(
            "STREAM_RECORD "
            + record["eventName"]
            + " "
            + key
            + " "
            + images
            + " "
            + record["eventSourceARN"]
        )
    logger.info("Processed %d records, skipped %d records", processed, skipped)
    if skipped:
        try:
            CLOUDWATCH.put_metric_data(
                Namespace=NAMESPACE,
                MetricData=[
                    {
                        "MetricName": "SkippedRecords",
                        "Value": skipped,
                        "Unit": "Count",
                        "Timestamp": datetime.utcnow(),
                    }
                ],
            )
        except Exception as error:  # noqa: BLE001
            logger.warning("Failed to publish skipped records metric: %s", error)
    return {"processed": processed, "skipped": skipped}
"#;

/// One row of the driving table: the table a write is made to and the stream its record comes
/// from. Each row takes an insert and then a change to ONE item of its table — the insert the
/// stream gives no `OldImage` and the modification it gives one.
struct Row<'a> {
    case: &'a str,
    table: &'a str,
    stream: &'a str,
}

/// The trust policy a Lambda execution role carries, so Lambda can run the function as it.
fn trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "lambda.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// One stream-enabled table's declaration.
fn table(name: &str) -> Value {
    json!({
        "Type": "AWS::DynamoDB::Table",
        "Properties": {
            "TableName": name,
            "AttributeDefinitions": [{"AttributeName": KEY_ATTRIBUTE, "AttributeType": "S"}],
            "KeySchema": [{"AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH"}],
            "BillingMode": "PAY_PER_REQUEST",
            "StreamSpecification": {"StreamViewType": STREAM_VIEW_TYPE},
        },
    })
}

/// One mapping's declaration: the stream of the table `logical` names, read from `LATEST`.
fn mapping(logical: &str) -> Value {
    json!({
        "Type": "AWS::Lambda::EventSourceMapping",
        "Properties": {
            "EventSourceArn": {"Fn::GetAtt": [logical, "StreamArn"]},
            "FunctionName": {"Ref": FUNCTION},
            "StartingPosition": STARTING_POSITION,
            "BatchSize": BATCH_SIZE,
            "MaximumRetryAttempts": MAXIMUM_RETRY_ATTEMPTS,
        },
    })
}

/// The whole estate as ONE template: two independent stream-enabled tables, the execution role,
/// the function that consumes both streams, and one mapping per table — with the identifiers a
/// client reads the estate back by published as outputs, the function's default log group among
/// them, and both named off the `Prefix` the create states.
fn template(prefix: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "two streamed request tables read by one Lambda function",
        "Parameters": {
            "Prefix": {"Type": "String", "Description": "what every resource is named off"},
            "MetricNamespace": {"Type": "String", "Description": "where the skip counter goes"},
        },
        "Resources": {
            PRIMARY_TABLE: table(&format!("{prefix}-primary")),
            SECONDARY_TABLE: table(&format!("{prefix}-secondary")),
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust_policy(),
                    "ManagedPolicyArns": [DYNAMODB_EXECUTION_POLICY],
                    "Policies": [{
                        "PolicyName": "publish-the-skip-counter",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": "cloudwatch:PutMetricData",
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            FUNCTION: {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": {"Fn::Sub": "${Prefix}-handler"},
                    "Runtime": RUNTIME,
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": [ROLE, "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "Environment": {
                        "Variables": {"METRIC_NAMESPACE": {"Ref": "MetricNamespace"}},
                    },
                    "Code": {"ZipFile": HANDLER},
                },
            },
            PRIMARY_MAPPING: mapping(PRIMARY_TABLE),
            SECONDARY_MAPPING: mapping(SECONDARY_TABLE),
        },
        "Outputs": {
            FUNCTION_NAME_OUTPUT: {"Value": {"Ref": FUNCTION}},
            LOG_GROUP_OUTPUT: {"Value": {"Fn::Sub": "/aws/lambda/${Prefix}-handler"}},
            PRIMARY_TABLE_OUTPUT: {"Value": {"Ref": PRIMARY_TABLE}},
            SECONDARY_TABLE_OUTPUT: {"Value": {"Ref": SECONDARY_TABLE}},
            PRIMARY_STREAM_OUTPUT: {"Value": {"Fn::GetAtt": [PRIMARY_TABLE, "StreamArn"]}},
            SECONDARY_STREAM_OUTPUT: {"Value": {"Fn::GetAtt": [SECONDARY_TABLE, "StreamArn"]}},
            PRIMARY_MAPPING_OUTPUT: {"Value": {"Ref": PRIMARY_MAPPING}},
            SECONDARY_MAPPING_OUTPUT: {"Value": {"Ref": SECONDARY_MAPPING}},
        },
    })
    .to_string()
}

/// Wait until the stack `addressed` names reports a TERMINAL status — CloudFormation's own
/// statuses end `_IN_PROGRESS` while an operation runs — and answer it with the answer it was read
/// from.
async fn settled(
    router: &MultiServiceRouter,
    addressed: &str,
    giving_up_at: Instant,
) -> (String, String) {
    loop {
        let reported = stack_status(router, addressed).await;
        if !reported.0.ends_with("_IN_PROGRESS") || Instant::now() >= giving_up_at {
            return reported;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One output of the settled stack.
fn output(case: &str, described: &str, key: &str) -> String {
    outputs_of(described)
        .remove(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key:?} output in {described}"))
}

/// Every mapping AWS Lambda holds for one function, through `ListEventSourceMappings`.
async fn mappings_of_function(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
) -> Vec<Value> {
    let answered = lambda(
        router,
        "GET",
        &format!("{MAPPINGS_URI}?FunctionName={function}"),
        None,
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from ListEventSourceMappings for {function:?}, got {} \
         with {:?}",
        answered.status,
        answered.text()
    );
    answered
        .json()
        .get("EventSourceMappings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Poll `GetEventSourceMapping` until the mapping reports `state`, and answer the last
/// configuration it reported — the states a mapping walks through are owed on its own clock, so
/// this waits for that CONDITION.
async fn mapping_in_state(
    router: &MultiServiceRouter,
    case: &str,
    uuid: &str,
    state: &str,
    giving_up_at: Instant,
) -> Value {
    loop {
        let answered = lambda(router, "GET", &format!("{MAPPINGS_URI}/{uuid}"), None).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected GetEventSourceMapping to resolve the id the stack published \
             ({uuid:?}), got {} with {:?}",
            answered.status,
            answered.text()
        );
        let read = answered.json();
        if read.get("State").and_then(Value::as_str) == Some(state)
            || Instant::now() >= giving_up_at
        {
            return read;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every message `group` holds right now, read the way a client reads a function's own output. A
/// group nothing has written to does not exist, which that service answers as a refusal rather
/// than as an empty list, so such an answer reads as nothing written — which is exactly what a
/// client polling for a line that has not arrived sees.
async fn messages(router: &MultiServiceRouter, group: &str) -> Vec<String> {
    let answered = logs(router, "FilterLogEvents", json!({"logGroupName": group})).await;
    if answered.status != 200 {
        return Vec::new();
    }
    answered
        .json()
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event.get("message").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// Look at `group` again until it holds a line carrying `wanted`, and answer every message it last
/// held — the delivery of a batch and the run behind it are owed on the mapping's own clock, so
/// this waits for that CONDITION.
async fn messages_carrying(
    router: &MultiServiceRouter,
    group: &str,
    wanted: &str,
    giving_up_at: Instant,
) -> Vec<String> {
    loop {
        let seen = messages(router, group).await;
        if seen.iter().any(|line| line.contains(wanted)) || Instant::now() >= giving_up_at {
            return seen;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// How many events one `FilterLogEvents` call answered, with the answer it was read from.
async fn filtered(router: &MultiServiceRouter, case: &str, body: Value) -> (usize, Value) {
    let answered = logs(router, "FilterLogEvents", body.clone()).await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from FilterLogEvents for {body}, got {} with {:?}",
        answered.status,
        answered.text()
    );
    let read = answered.json();
    let count = read
        .get("events")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    (count, read)
}

/// Write one item to `table` under `key`, as a client drives the estate.
async fn write_item(router: &MultiServiceRouter, case: &str, table: &str, key: &str, value: &str) {
    let (status, answered) = dynamodb(
        router,
        "PutItem",
        &json!({
            "TableName": table,
            "Item": {
                KEY_ATTRIBUTE: {"S": key},
                VALUE_ATTRIBUTE: {"S": value},
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from PutItem on {table:?} under {key:?}, got {status} \
         with body {answered}"
    );
}

/// The epoch milliseconds of now, which is what a time-windowed log read is stated in
/// (`FilterLogEvents$startTime`).
fn now_millis() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_millis(),
    )
    .expect("the epoch milliseconds fit in an i64")
}

/// RULE: a `LATEST` mapping hands its function every record written after it was created, for as
/// long as it reports a polling state, and each run's output lands in the function's own log group
/// however often that group has been deleted in between — then `Enabled=false` pauses both
/// mappings and the stack's delete settles terminally.
#[tokio::test]
async fn a_latest_stream_estate_keeps_delivering_across_a_reaped_log_group() {
    let case = "two LATEST mappings on one function, over a reaped log group";
    let router = emulator();
    let prefix = "xsvc-latest-reaped";
    let stack = "xsvc-latest-reaped-estate";
    let giving_up_at = Instant::now() + WAIT;
    let body = template(prefix);

    let (status, answered) = cloudformation(
        &router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &body),
            ("Parameters.member.1.ParameterKey", "Prefix"),
            ("Parameters.member.1.ParameterValue", prefix),
            ("Parameters.member.2.ParameterKey", "MetricNamespace"),
            ("Parameters.member.2.ParameterValue", METRIC_NAMESPACE),
            // The template declares an IAM role, which a create acknowledges before
            // CloudFormation provisions it.
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {answered}"
    );
    // The stack's own id, which is how a client addresses a stack that has been deleted: a
    // deleted stack is no longer resolved by name.
    let stack_id = opt_element(&answered, "StackId")
        .unwrap_or_else(|| panic!("case {case:?}: no StackId in {answered}"));

    // 1. The deploy settles terminally, and publishes the estate's identifiers.
    let (reported, described) = settled(&router, stack, giving_up_at).await;
    assert_eq!(
        reported, CREATE_COMPLETE,
        "case {case:?}: expected the stack to settle {CREATE_COMPLETE}, got {described}"
    );
    let function = output(case, &described, FUNCTION_NAME_OUTPUT);
    let group = output(case, &described, LOG_GROUP_OUTPUT);
    assert_eq!(
        group,
        format!("{LAMBDA_LOG_GROUP_PREFIX}{function}"),
        "case {case:?}: expected the published log group to be the function's default one, got \
         {group:?} for {function:?}"
    );
    let primary = output(case, &described, PRIMARY_TABLE_OUTPUT);
    let secondary = output(case, &described, SECONDARY_TABLE_OUTPUT);
    let primary_stream = output(case, &described, PRIMARY_STREAM_OUTPUT);
    let secondary_stream = output(case, &described, SECONDARY_STREAM_OUTPUT);
    let primary_mapping = output(case, &described, PRIMARY_MAPPING_OUTPUT);
    let secondary_mapping = output(case, &described, SECONDARY_MAPPING_OUTPUT);

    // 2. Each published stream is the live one of the table it was read off, capturing what the
    //    declaration asked for.
    for (table, stream) in [
        (&primary, &primary_stream),
        (&secondary, &secondary_stream),
    ] {
        let (status, read) = described_table(&router, table).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DynamoDB to resolve {table:?}, got {status} with {read}"
        );
        assert_eq!(
            read["Table"]["LatestStreamArn"],
            json!(stream),
            "case {case:?}: expected the published stream of {table:?} to be the live one, got \
             {read}"
        );
        assert_eq!(
            read["Table"]["StreamSpecification"]["StreamViewType"],
            json!(STREAM_VIEW_TYPE),
            "case {case:?}: expected {table:?} to capture {STREAM_VIEW_TYPE}, got {read}"
        );
    }

    // 3. Lambda holds exactly the two declared mappings for the function, each reading the stream
    //    it was declared against with the settings the declaration stated.
    for (uuid, stream) in [
        (&primary_mapping, &primary_stream),
        (&secondary_mapping, &secondary_stream),
    ] {
        let read = mapping_in_state(&router, case, uuid, MAPPING_STATE_ENABLED, giving_up_at).await;
        assert_eq!(
            read.get("State").and_then(Value::as_str),
            Some(MAPPING_STATE_ENABLED),
            "case {case:?}: expected the mapping {uuid:?} to reach {MAPPING_STATE_ENABLED}, got \
             {read}"
        );
        assert_eq!(
            read.get("EventSourceArn").and_then(Value::as_str),
            Some(stream.as_str()),
            "case {case:?}: expected the mapping {uuid:?} to read {stream:?}, got {read}"
        );
    }
    let listed = mappings_of_function(&router, case, &function).await;
    let ids: Vec<&str> = listed
        .iter()
        .filter_map(|read| read.get("UUID").and_then(Value::as_str))
        .collect();
    assert_eq!(
        ids.len(),
        2,
        "case {case:?}: expected the two declared mappings of {function:?}, got {listed:?}"
    );
    for uuid in [&primary_mapping, &secondary_mapping] {
        assert!(
            ids.contains(&uuid.as_str()),
            "case {case:?}: expected the listing to carry the published id {uuid:?}, got {ids:?}"
        );
    }
    for read in &listed {
        assert_eq!(
            read.get("StartingPosition").and_then(Value::as_str),
            Some(STARTING_POSITION),
            "case {case:?}: expected every mapping to read from {STARTING_POSITION}, got {read}"
        );
        assert_eq!(
            read.get("BatchSize").and_then(Value::as_u64),
            Some(BATCH_SIZE),
            "case {case:?}: expected the declared batch size {BATCH_SIZE}, got {read}"
        );
        assert_eq!(
            read.get("MaximumRetryAttempts").and_then(Value::as_i64),
            Some(MAXIMUM_RETRY_ATTEMPTS),
            "case {case:?}: expected the declared retry allowance {MAXIMUM_RETRY_ATTEMPTS}, got \
             {read}"
        );
    }

    // 4. ARMING: a write made to each table after its mapping was created is handed to the
    //    function, whose line names the stream the record came from.
    let rows = [
        Row {
            case: "the primary table",
            table: &primary,
            stream: &primary_stream,
        },
        Row {
            case: "the secondary table",
            table: &secondary,
            stream: &secondary_stream,
        },
    ];
    for row in &rows {
        let key = format!("arm-{}", row.table);
        write_item(&router, row.case, row.table, &key, "ARMING").await;
        let armed = format!("{MARKER} INSERT {key} {WITHOUT_OLD_IMAGE} {}", row.stream);
        let seen = messages_carrying(&router, &group, &armed, giving_up_at).await;
        assert!(
            seen.iter().any(|line| line.contains(&armed)),
            "case {case:?}/{}: expected the armed mapping to hand the write over as {armed:?}, \
             got {seen:?}",
            row.case
        );
    }

    // 5. The log group is REAPED — emptied the way a client empties it between two rounds of
    //    writes — and nothing is readable under it afterwards.
    let answered = logs(&router, "DeleteLogGroup", json!({"logGroupName": group})).await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from DeleteLogGroup on {group:?}, got {} with {:?}",
        answered.status,
        answered.text()
    );
    let left = messages(&router, &group).await;
    assert!(
        left.is_empty(),
        "case {case:?}: expected {group:?} to hold nothing once deleted, got {left:?}"
    );

    // 6. And both mappings go on delivering into the group that comes back: each table takes an
    //    insert and then a change to the SAME item, and the function reports both — the insert
    //    with no `OldImage` and the change with one.
    let round_started = now_millis();
    for row in &rows {
        let key = format!("solve-{}", row.table);
        for (change, value, images) in [
            ("INSERT", "IN_PROGRESS", WITHOUT_OLD_IMAGE),
            ("MODIFY", "DONE", WITH_OLD_IMAGE),
        ] {
            write_item(&router, row.case, row.table, &key, value).await;
            let wanted = format!("{MARKER} {change} {key} {images} {}", row.stream);
            let seen = messages_carrying(&router, &group, &wanted, giving_up_at).await;
            assert!(
                seen.iter().any(|line| line.contains(&wanted)),
                "case {case:?}/{}: expected the {change} to reach the function as {wanted:?} \
                 after the log group was reaped, got {seen:?}",
                row.case
            );
            // The run's own log is its own lines and no others: a function whose role carries the
            // publish grant leaves no record of a failed publish behind.
            assert!(
                !seen.iter().any(|line| line.contains(PUBLISH_FAILURE)),
                "case {case:?}/{}: expected no {PUBLISH_FAILURE:?} line, got {seen:?}",
                row.case
            );
        }
    }
    let delivered = messages(&router, &group).await;
    let records: Vec<&String> = delivered
        .iter()
        .filter(|line| line.contains(MARKER))
        .collect();
    assert_eq!(
        records.len(),
        4,
        "case {case:?}: expected one line per record of the round after the reap (two per table), \
         got {delivered:?}"
    );
    assert!(
        delivered
            .iter()
            .any(|line| line.contains("Processed 0 records, skipped 1 records"))
            && delivered
                .iter()
                .any(|line| line.contains("Processed 1 records, skipped 0 records")),
        "case {case:?}: expected the handler's own summary of each batch, got {delivered:?}"
    );

    // 7. ...and a client reads those lines back however it addresses the group: the whole group,
    //    the window the round falls in, a pattern over the records, and one of its streams.
    let (whole, _) = filtered(&router, case, json!({"logGroupName": group})).await;
    let (windowed, _) = filtered(
        &router,
        case,
        json!({"logGroupName": group, "startTime": round_started - 1}),
    )
    .await;
    assert_eq!(
        windowed, whole,
        "case {case:?}: expected the window the round falls in to carry every line of it ({whole} \
         of them), got {windowed}"
    );
    let (matching, _) = filtered(
        &router,
        case,
        json!({"logGroupName": group, "filterPattern": format!("\"{MARKER}\"")}),
    )
    .await;
    assert_eq!(
        matching,
        records.len(),
        "case {case:?}: expected the pattern over {MARKER:?} to select exactly the record lines, \
         got {matching} of {delivered:?}"
    );
    let streams = logs(
        &router,
        "DescribeLogStreams",
        json!({"logGroupName": group, "orderBy": "LastEventTime", "descending": true}),
    )
    .await;
    assert_eq!(
        streams.status,
        200,
        "case {case:?}: expected HTTP 200 from DescribeLogStreams on {group:?}, got {} with {:?}",
        streams.status,
        streams.text()
    );
    let newest_name = streams
        .json()
        .get("logStreams")
        .and_then(Value::as_array)
        .and_then(|found| found.first().cloned())
        .and_then(|stream| {
            stream
                .get("logStreamName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected the re-created group to hold a named stream, got {:?}",
                streams.text()
            )
        });
    let (per_stream, _) = filtered(
        &router,
        case,
        json!({"logGroupName": group, "logStreamNames": [newest_name.clone()]}),
    )
    .await;
    assert!(
        per_stream > 0 && per_stream <= whole,
        "case {case:?}: expected the newest stream {newest_name:?} of {whole} lines to carry some \
         of them, got {per_stream}"
    );

    // 8. Pausing a mapping is reported as the state it polls in no longer, for both of them.
    for uuid in [&primary_mapping, &secondary_mapping] {
        let answered = lambda(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            Some(json!({"Enabled": false})),
        )
        .await;
        assert_eq!(
            answered.status,
            202,
            "case {case:?}: expected HTTP 202 from UpdateEventSourceMapping on {uuid:?}, got {} \
             with {:?}",
            answered.status,
            answered.text()
        );
        let read =
            mapping_in_state(&router, case, uuid, MAPPING_STATE_DISABLED, giving_up_at).await;
        assert_eq!(
            read.get("State").and_then(Value::as_str),
            Some(MAPPING_STATE_DISABLED),
            "case {case:?}: expected the paused mapping {uuid:?} to report \
             {MAPPING_STATE_DISABLED}, got {read}"
        );
    }

    // 9. And the estate is torn down: the delete settles terminally, and the stack is then no
    //    stack a resource read resolves.
    let (status, requested) = cloudformation(&router, "DeleteStack", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {requested}"
    );
    let (reported, described) = settled(&router, &stack_id, giving_up_at).await;
    assert_eq!(
        reported, DELETE_COMPLETE,
        "case {case:?}: expected the stack to settle {DELETE_COMPLETE}, got {described}"
    );
    let (status, refused) =
        cloudformation(&router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the resources of a deleted stack to be refused, got {status} \
         with body {refused}"
    );
    assert_eq!(
        element(&refused, "Code"),
        VALIDATION_ERROR,
        "case {case:?}: expected the refusal to carry {VALIDATION_ERROR}, got {refused}"
    );
}

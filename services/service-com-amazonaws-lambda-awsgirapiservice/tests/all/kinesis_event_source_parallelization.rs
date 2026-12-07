// SPDX-License-Identifier: CC0-1.0

//! How many batches of ONE shard of an Amazon Kinesis data stream an event source mapping
//! processes at a time, and what that concurrency may not disturb, end to end over the wire
//! with Kinesis, IAM and CloudWatch mounted beside Lambda on ONE engine.
//!
//! RULE: `ParallelizationFactor` is "(Kinesis and DynamoDB Streams only) the number of batches
//! to process from each shard concurrently"
//! (`smithy_query(query="doc", shape="CreateEventSourceMappingRequest",
//! member="ParallelizationFactor")`), so a mapping configuring one reads EVERY record of each
//! shard it is mapped to and hands it over exactly once, in that many batches in flight
//! together, with the records sharing one partition key handed over in the order the shard
//! holds them — they go to the SAME batch, so two of them are never in flight beside each
//! other.
//!
//! Each half's evidence is read where a client reads it: the delivery comes off a SECOND
//! stream the handler forwards the partition key and sequence number of every record it was
//! handed onto, so a row passes only if the records really reached the handler, in an order a
//! client can read back; the concurrency comes off Lambda's own `ConcurrentExecutions` series,
//! whose datapoints are the observations of that gauge at the instants it rises.
//!
//! The first table's rows differ along what the rule generalises over: the
//! `ParallelizationFactor` configured (none, the published minimum, a value inside the
//! published range, the published maximum), how many records one batch holds, how many
//! partition keys the records are spread over and how many records each key carries. The
//! second table's rows differ along whether the mapping asks for several batches at once at
//! all.
//!
//! Nothing here waits a span of its own: every wait looks again until what it waits for is
//! there or a generous deadline passes.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::STARTING_POSITION_TRIM_HORIZON;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{allow, given_role, logs_only, KINESIS_READS};
use crate::event_source_mapping_scaling_concurrency::observed_concurrency;
use crate::kinesis_event_source_delivery::{
    get_mapping, given_stream, kinesis, lambda, MAPPINGS_URI,
};
use crate::kinesis_event_source_handler_writes_kinesis::SinkReader;
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The runtime every function below is created with, and the module and attribute its package
/// exposes its handler as.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// How long one invocation of a handler is given, as the function's own `Timeout`: well past
/// what a run needs, because what is under test is the delivery and not how fast an interpreter
/// gets through a handler.
const FUNCTION_TIMEOUT: u64 = 30;

/// How long a wait for work nothing asked for — the streams settling, the mapping settling,
/// every record of a row reaching the handler — is given before the row is a failure, and how
/// long between two looks. Generous: a row fails only when the work did not happen at all.
const BUDGET: Duration = Duration::from_secs(60);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The one `State` a mapping that is reading rests in
/// (`smithy_query(query="shape", shape="EventSourceMappingConfiguration", member="State")`).
const STATE_ENABLED: &str = "Enabled";

/// The range `ParallelizationFactor` admits
/// (`smithy_query(query="shape", shape="ParallelizationFactor")`: `@range(min: 1, max: 10)`).
const PARALLELIZATION_MIN: i64 = 1;
/// See [`PARALLELIZATION_MIN`].
const PARALLELIZATION_MAX: i64 = 10;

/// How long the overlap table's handler holds its execution environment, in the seconds
/// `time.sleep` takes. Short, because the run capacity of this process is shared with every
/// test beside it — and it is the HANDLER's own run, not a wait this suite makes: a mapping
/// handing its batches over one after another would take one of these per batch, and one
/// handing them over together takes one for all of them.
const HELD_SECONDS: f64 = 0.5;

/// The least concurrency a row accepts as evidence that the batches of one shard really were in
/// flight together: two invocations of the function at one instant.
const OVERLAP: f64 = 2.0;

/// The most concurrency a mapping that processes one batch at a time may be seen holding.
const SERIAL: f64 = 1.0;

/// Lambda, Kinesis, IAM and CloudWatch over ONE shared engine, as `core/router/src/lib.rs`
/// mounts them: the records are put and read back where a client puts and reads them, the role
/// Lambda reads the source stream as is the one IAM holds, and the concurrency the invocations
/// reached is read off the series CloudWatch holds.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// The handler the delivery table runs: for each record of the batch it was handed it forwards
/// that record's partition key and sequence number onto the sink stream, in the order the batch
/// holds them.
///
/// It computes nothing: what reaches the sink is what the poller handed over, so both the
/// delivery and its order are the emulator's own.
const FORWARDING_HANDLER: &str = r#"
import json
import os

import boto3

SINK = os.environ["SINK_STREAM"]
CLIENT = boto3.client("kinesis")


def lambda_handler(event, context):
    forwarded = [
        {
            "pk": record["kinesis"]["partitionKey"],
            "seq": record["kinesis"]["sequenceNumber"],
        }
        for record in event["Records"]
    ]
    if not forwarded:
        raise ValueError("a batch was handed over holding no record")
    CLIENT.put_record(
        StreamName=SINK,
        Data=json.dumps({"records": forwarded}).encode("utf-8"),
        PartitionKey=forwarded[0]["pk"],
    )
    return {"forwarded": len(forwarded)}
"#;

/// The handler the overlap table runs: it HOLDS its execution environment for a span before it
/// forwards what it was handed, which is what makes two batches of one shard observable as
/// concurrent at all.
fn holding_handler() -> String {
    format!(
        r#"
import json
import os
import time

import boto3

SINK = os.environ["SINK_STREAM"]
CLIENT = boto3.client("kinesis")


def lambda_handler(event, context):
    forwarded = [
        {{
            "pk": record["kinesis"]["partitionKey"],
            "seq": record["kinesis"]["sequenceNumber"],
        }}
        for record in event["Records"]
    ]
    if not forwarded:
        raise ValueError("a batch was handed over holding no record")
    time.sleep({HELD_SECONDS})
    CLIENT.put_record(
        StreamName=SINK,
        Data=json.dumps({{"records": forwarded}}).encode("utf-8"),
        PartitionKey=forwarded[0]["pk"],
    )
    return {{"forwarded": len(forwarded)}}
"#
    )
}

/// One row of the delivery table: what the mapping asks for, and the records waiting for it in
/// the shard.
struct Row {
    case: &'static str,
    /// `ParallelizationFactor`, or `None` for a mapping that configures none.
    parallelization_factor: Option<i64>,
    /// `BatchSize`: "the maximum number of records in each batch that Lambda pulls from your
    /// stream or queue".
    batch_size: i64,
    /// The partition keys the records are put under.
    keys: &'static [&'static str],
    /// How many records are put under EACH of those keys.
    per_key: usize,
}

/// The catalog: a mapping configuring no `ParallelizationFactor`, ones configuring each end of
/// the published range and one inside it, over batches of one and of several records, and over
/// records spread across one and several partition keys.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no parallelization configured",
            parallelization_factor: None,
            batch_size: 1,
            keys: &["alpha", "bravo"],
            per_key: 2,
        },
        Row {
            case: "the published minimum parallelization",
            parallelization_factor: Some(PARALLELIZATION_MIN),
            batch_size: 2,
            keys: &["alpha", "bravo"],
            per_key: 2,
        },
        Row {
            case: "a parallelization inside the published range",
            parallelization_factor: Some(3),
            batch_size: 2,
            keys: &["alpha", "bravo", "charlie"],
            per_key: 2,
        },
        Row {
            case: "the published maximum parallelization, one record per batch",
            parallelization_factor: Some(PARALLELIZATION_MAX),
            batch_size: 1,
            keys: &["alpha", "bravo", "charlie", "delta"],
            per_key: 3,
        },
        Row {
            case: "the published maximum parallelization over one partition key",
            parallelization_factor: Some(PARALLELIZATION_MAX),
            batch_size: 1,
            keys: &["alpha"],
            per_key: 4,
        },
    ]
}

/// A function whose package RUNS `source`, running as `role_arn` and told through its
/// environment which stream to forward onto, waited out to `Active`.
async fn given_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    sink: &str,
    source: &str,
) {
    let (status, created) = lambda(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Environment": { "Variables": { "SINK_STREAM": sink } },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)),
            },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateFunction answered {status} {created}"
    );
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, read) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetFunctionConfiguration answered {status} {read}"
        );
        if read["State"] == json!("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the function never became Active: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The execution role the function runs as: Lambda reads the source stream as this role and
/// the handler writes the sink as itself, so it carries both grants, as a client wiring this
/// pipeline gives it. Answers the ARN IAM persisted.
async fn given_pipeline_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    source_arn: &str,
    sink_arn: &str,
) -> String {
    given_role(
        router,
        case,
        name,
        Some(json!([
            logs_only(),
            allow("kinesis", &KINESIS_READS, source_arn),
            allow("kinesis", &["PutRecord"], sink_arn),
        ])),
    )
    .await
}

/// Create an `Enabled` mapping from `stream_arn` to `function`, reading from the oldest record
/// the stream holds, with `batch_size` and the `ParallelizationFactor` `factor` names when it
/// names one; waited out to the one `State` a reading mapping rests in, and answers what the
/// create echoed for that factor.
async fn given_mapping(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    stream_arn: &str,
    batch_size: i64,
    factor: Option<i64>,
) -> Value {
    let mut body = json!({
        "FunctionName": function,
        "EventSourceArn": stream_arn,
        "StartingPosition": STARTING_POSITION_TRIM_HORIZON,
        "BatchSize": batch_size,
        "Enabled": true,
    });
    if let Some(factor) = factor {
        body["ParallelizationFactor"] = json!(factor);
    }
    let (status, created) = lambda(router, "POST", MAPPINGS_URI, &body).await;
    assert_eq!(
        status, 202,
        "case {case:?}: CreateEventSourceMapping answered {status} {created}"
    );
    let uuid = created["UUID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no UUID in {created}"))
        .to_string();
    let echoed = created["ParallelizationFactor"].clone();
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = get_mapping(router, case, &uuid).await;
        if read["State"] == json!(STATE_ENABLED) {
            return echoed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping never reported {STATE_ENABLED}: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Put one record under `partition_key` carrying `payload`, answering the sequence number the
/// stream assigned it.
async fn put_record(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    partition_key: &str,
    payload: &str,
) -> String {
    let (status, written) = kinesis(
        router,
        "PutRecord",
        &json!({
            "StreamName": stream,
            "Data": base64::engine::general_purpose::STANDARD.encode(payload.as_bytes()),
            "PartitionKey": partition_key,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRecord answered {status} {written}"
    );
    written["SequenceNumber"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no SequenceNumber in {written}"))
        .to_string()
}

/// Every `{pk, seq}` the sink has handed over since the last look, in the order the forwarded
/// batches arrived, appended to `held`.
async fn drain_forwarded(
    router: &MultiServiceRouter,
    case: &str,
    reader: &mut SinkReader,
    held: &mut Vec<(String, String)>,
) {
    for batch in reader.drain(router, case).await {
        for record in batch["records"].as_array().cloned().unwrap_or_default() {
            held.push((
                record["pk"].as_str().unwrap_or_default().to_string(),
                record["seq"].as_str().unwrap_or_default().to_string(),
            ));
        }
    }
}

/// Wait until the sink has handed over one forwarded entry per record put, answering them in
/// the order they were forwarded. The deadline is a ceiling on patience, never a span anything
/// counts on.
async fn awaited_delivery(
    router: &MultiServiceRouter,
    case: &str,
    reader: &mut SinkReader,
    expected: usize,
) -> Vec<(String, String)> {
    let mut held: Vec<(String, String)> = Vec::new();
    let deadline = Instant::now() + BUDGET;
    loop {
        drain_forwarded(router, case, reader, &mut held).await;
        if held.len() >= expected {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the mapping to hand all {expected} record(s) of the shard \
             to its function, got {}: {held:?}",
            held.len()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Wait until the function has been seen holding at least `wanted` concurrent executions,
/// answering the most it was seen holding — the deadline is a ceiling on patience, never a span
/// anything counts on.
async fn concurrency_reached(
    router: &MultiServiceRouter,
    case: &str,
    function: &str,
    wanted: f64,
) -> f64 {
    let deadline = Instant::now() + BUDGET;
    let mut observed = 0.0f64;
    loop {
        observed = observed.max(observed_concurrency(router, case, function).await);
        if observed >= wanted || Instant::now() >= deadline {
            return observed;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: a mapping on a Kinesis data stream reads every record of its shard and hands it over
/// exactly once whatever `ParallelizationFactor` it configures, and the records of one
/// partition key are handed over in the order the shard holds them.
#[tokio::test]
async fn every_record_of_one_shard_is_delivered_once_in_per_key_order() {
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let router = emulator();
        let source = format!("kinesis-pf-source-{index}");
        let sink = format!("kinesis-pf-sink-{index}");
        let function = format!("kinesis-pf-fn-{index}");
        let source_arn = given_stream(&router, case, &source, 1).await;
        let sink_arn = given_stream(&router, case, &sink, 1).await;
        let role = given_pipeline_role(
            &router,
            case,
            &format!("kinesis-pf-role-{index}"),
            &source_arn,
            &sink_arn,
        )
        .await;
        given_function(&router, case, &function, &role, &sink, FORWARDING_HANDLER).await;
        let mut reader = SinkReader::of(&router, case, &sink).await;
        let echoed = given_mapping(
            &router,
            case,
            &function,
            &source_arn,
            row.batch_size,
            row.parallelization_factor,
        )
        .await;
        if let Some(factor) = row.parallelization_factor {
            assert_eq!(
                echoed,
                json!(factor),
                "case {case:?}: the mapping must echo the factor it was created with, got \
                 {echoed}"
            );
        }

        // The put order per key is what the delivery is judged against: the records of one key
        // are interleaved with the others, as a producer writing several keys onto one shard
        // puts them.
        let mut put: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for round in 0..row.per_key {
            for key in row.keys {
                let sequence_number =
                    put_record(&router, case, &source, key, &format!("{key}-{round}")).await;
                put.entry(key).or_default().push(sequence_number);
            }
        }
        let expected: usize = row.keys.len() * row.per_key;

        let delivered = awaited_delivery(&router, case, &mut reader, expected).await;
        assert_eq!(
            delivered.len(),
            expected,
            "case {case:?}: every record must be handed over exactly once, got {delivered:?}"
        );
        for (key, sequence_numbers) in &put {
            let per_key: Vec<String> = delivered
                .iter()
                .filter(|(pk, _)| pk == key)
                .map(|(_, seq)| seq.clone())
                .collect();
            assert_eq!(
                &per_key, sequence_numbers,
                "case {case:?}: the records of {key:?} must be handed over once each, in the \
                 order they were put, got {per_key:?}"
            );
        }
    }
}

/// RULE, the other half: the batches of one shard a mapping configures several of really are
/// in flight at the same instant, while a mapping configuring none keeps one batch at a time.
#[tokio::test]
async fn the_batches_of_one_shard_are_in_flight_as_the_factor_asks() {
    // (case, the `ParallelizationFactor`, whether its batches must be seen in flight together)
    let overlaps: &[(&str, Option<i64>, bool)] = &[
        ("no parallelization configured", None, false),
        (
            "the published maximum parallelization",
            Some(PARALLELIZATION_MAX),
            true,
        ),
    ];
    // One record per partition key, so the records of a pass go to batches of their own: the
    // records of ONE key would be handed over one after another whatever the factor is.
    let keys = ["alpha", "bravo", "charlie", "delta"];
    for (index, (case, factor, overlaps)) in overlaps.iter().copied().enumerate() {
        let router = emulator();
        let source = format!("kinesis-pf-overlap-source-{index}");
        let sink = format!("kinesis-pf-overlap-sink-{index}");
        let function = format!("kinesis-pf-overlap-fn-{index}");
        let source_arn = given_stream(&router, case, &source, 1).await;
        let sink_arn = given_stream(&router, case, &sink, 1).await;
        let role = given_pipeline_role(
            &router,
            case,
            &format!("kinesis-pf-overlap-role-{index}"),
            &source_arn,
            &sink_arn,
        )
        .await;
        given_function(&router, case, &function, &role, &sink, &holding_handler()).await;
        let mut reader = SinkReader::of(&router, case, &sink).await;
        // The backlog is in the shard BEFORE the mapping reads it: what the mapping does with
        // several records waiting at once is the question the row asks.
        for key in keys {
            put_record(&router, case, &source, key, &format!("{key}-held")).await;
        }
        given_mapping(&router, case, &function, &source_arn, 1, factor).await;

        let delivered = awaited_delivery(&router, case, &mut reader, keys.len()).await;
        assert_eq!(
            delivered.len(),
            keys.len(),
            "case {case:?}: every record of the shard must reach the handler, got {delivered:?}"
        );
        if overlaps {
            let observed = concurrency_reached(&router, case, &function, OVERLAP).await;
            assert!(
                observed >= OVERLAP,
                "case {case:?}: expected the function to be seen holding at least {OVERLAP} \
                 concurrent executions, got {observed}"
            );
        } else {
            let observed = observed_concurrency(&router, case, &function).await;
            assert!(
                observed <= SERIAL,
                "case {case:?}: a mapping processing one batch at a time must never be seen \
                 holding more than {SERIAL} concurrent execution, got {observed}"
            );
        }
    }
}

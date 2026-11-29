// SPDX-License-Identifier: CC0-1.0

//! A RUNNING fault-injection experiment makes the reads of the Kinesis data streams it
//! targets FAIL, and only those reads.
//!
//! RULE: while an experiment's action that injects an error into a data stream's reads is
//! running, a `GetRecords` whose iterator names one of the streams the action's target
//! resolved to is answered with that action's error class — HTTP 400
//! `ExpiredIteratorException` "Iterator expired." for the expired-iterator action — for the
//! share of the calls the action's `percentage` asked for, and every other call is served
//! exactly as before: a read of a stream the action does not target, the `GetShardIterator`
//! a reader obtains a fresh position with, and any read once the experiment is no longer
//! running. The injection is the affected service's own answer, so a client's reader sees
//! the error class Kinesis models rather than anything FIS reports.
//!
//! Two services have to agree for that to hold, which is why this is the suite that can pin
//! it end to end: FIS runs the experiment that publishes the fault, and Amazon Kinesis Data
//! Streams is the service whose reads answer it. They read ONE engine, as the production
//! router mounts them.
//!
//! The recorded flow this was derived from is one row (an expired-iterator action of
//! `duration` PT1M and `percentage` 100 over one of two streams). The rows differ along what
//! the rule generalises over: whether the action states a `percentage` at all and what share
//! it states (the whole share, and none of it), and the `duration` it asks for. Beside the
//! table: the untargeted stream keeps serving throughout, a fresh `GetShardIterator` is
//! served while the fault is live, and the targeted stream serves its records again once the
//! run has ended on its own clock.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here signs for.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix of the Kinesis data plane.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The action whose fault this suite drives, as the FIS action catalog publishes it.
const EXPIRED_ITERATOR_ACTION: &str = "aws:kinesis:stream-expired-iterator-exception";

/// The error class Kinesis models for a read it will not serve from the position it was
/// given, which is what the action above injects.
const EXPIRED_ITERATOR_CODE: &str = "ExpiredIteratorException";

/// The sentence that error class carries when an experiment injected it.
const EXPIRED_ITERATOR_MESSAGE: &str = "Iterator expired.";

/// A role ARN the emulator's IAM store holds no role for, which is all a template needs
/// here: the execution-role trust rule is pinned by `fis_execution_role_trust.rs`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/fis-kinesis";

/// The stream the experiments target.
const TARGETED_STREAM: &str = "fis-targeted";

/// The stream no experiment targets: the reads a fault must spare.
const SPARED_STREAM: &str = "fis-bystander";

/// The record every stream here is seeded with.
const PAYLOAD: &[u8] = b"fis-kinesis-payload";

/// How long a row may wait for a condition the emulator reaches on its own clock: the move
/// to `running`, the fault becoming live, or a read recovering. Generous on purpose \u2014 what
/// a row waits for is a CONDITION it looks again for, never a span it measures.
const CONDITION_BUDGET: Duration = Duration::from_secs(30);

/// How long a row may wait for an experiment to reach a terminal status: the whole
/// compressed run window, its transitions, and slack for a loaded machine.
const TERMINAL_BUDGET: Duration = Duration::from_secs(60);

/// How long a poll waits between reads.
const INTERVAL: Duration = Duration::from_millis(50);

/// One emulator carrying FIS and Amazon Kinesis Data Streams over ONE shared engine,
/// exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_fis_faultinjectionsimulator::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=deadbeef"
    )
}

/// One awsJson1_1 call to the Kinesis data plane.
async fn kinesis(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("kinesis.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{KINESIS_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("kinesis"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Kinesis call that must be served.
async fn kinesis_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = kinesis(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to be served, got {status} with {answer}"
    );
    answer
}

/// One restJson1 call to FIS.
async fn fis(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| Bytes::from(serde_json::to_vec(&value).expect("the test body serializes")))
        .unwrap_or_default();
    let request = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("fis.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("fis"))
        .body(payload)
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The `__type` an awsJson1_1 error body carries, reduced to the error's shape name.
fn error_code(answer: &Value) -> String {
    answer
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` an error body carries, under either casing the protocols use.
fn error_message(answer: &Value) -> String {
    answer
        .get("message")
        .or_else(|| answer.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create `name` with one shard, wait for it to report `ACTIVE`, seed it with one record, and
/// answer the ARN Kinesis itself reports for it \u2014 which is the ARN a FIS target names it by.
async fn seeded_stream(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    kinesis_ok(
        router,
        case,
        "CreateStream",
        &json!({ "StreamName": name, "ShardCount": 1 }),
    )
    .await;
    let deadline = Instant::now() + CONDITION_BUDGET;
    let arn = loop {
        let summary = kinesis_ok(
            router,
            case,
            "DescribeStreamSummary",
            &json!({ "StreamName": name }),
        )
        .await;
        let described = &summary["StreamDescriptionSummary"];
        if described["StreamStatus"].as_str() == Some("ACTIVE") {
            break described["StreamARN"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: the stream summary carries no StreamARN"))
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {name} to reach ACTIVE within {CONDITION_BUDGET:?}, it is \
             {:?}",
            described["StreamStatus"]
        );
        tokio::time::sleep(INTERVAL).await;
    };
    kinesis_ok(
        router,
        case,
        "PutRecord",
        &json!({
            "StreamName": name,
            "PartitionKey": name,
            "Data": aws_smithy_types::base64::encode(PAYLOAD)
        }),
    )
    .await;
    arn
}

/// What one read of a stream answered: its status, the error code and message when it
/// carries one, and how many records it served.
struct Read {
    status: u16,
    code: String,
    message: String,
    records: usize,
}

/// Obtain a fresh iterator for the one shard of `name` and read it once \u2014 the two calls a
/// consumer makes, which is also how a reader recovers from an expired iterator. The
/// `GetShardIterator` is asserted to be SERVED, because the fault is on the read.
async fn read_once(router: &MultiServiceRouter, case: &str, name: &str) -> Read {
    let shard = kinesis_ok(router, case, "ListShards", &json!({ "StreamName": name }))
        .await["Shards"][0]["ShardId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {name} reports no shard"))
        .to_string();
    let iterator = kinesis_ok(
        router,
        case,
        "GetShardIterator",
        &json!({
            "StreamName": name,
            "ShardId": shard,
            "ShardIteratorType": "TRIM_HORIZON"
        }),
    )
    .await["ShardIterator"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetShardIterator answered no iterator"))
        .to_string();
    let (status, answer) = kinesis(router, "GetRecords", &json!({ "ShardIterator": iterator })).await;
    Read {
        status,
        code: error_code(&answer),
        message: error_message(&answer),
        records: answer["Records"].as_array().map(Vec::len).unwrap_or_default(),
    }
}

/// Create a template whose one action injects `EXPIRED_ITERATOR_ACTION` with `parameters`
/// against the stream `stream_arn`, and answer its id.
async fn create_template(
    router: &MultiServiceRouter,
    case: &str,
    stream_arn: &str,
    parameters: Value,
) -> String {
    let (status, body) = fis(
        router,
        "POST",
        "/experimentTemplates",
        Some(json!({
            "clientToken": format!("template-{}", case.replace(' ', "-")),
            "description": format!("the injected stream fault: {case}"),
            "roleArn": ROLE_ARN,
            "stopConditions": [{ "source": "none" }],
            "targets": {
                "Streams": {
                    "resourceType": "aws:kinesis:stream",
                    "resourceArns": [stream_arn],
                    "selectionMode": "ALL"
                }
            },
            "actions": {
                "expire": {
                    "actionId": EXPIRED_ITERATOR_ACTION,
                    "parameters": parameters,
                    "targets": { "KinesisStreams": "Streams" }
                }
            }
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateExperimentTemplate expected 200, got {status}: {body}"
    );
    body["experimentTemplate"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no template id in {body}"))
        .to_string()
}

/// Start an experiment of `template_id` and answer its id.
async fn start_experiment(router: &MultiServiceRouter, case: &str, template_id: &str) -> String {
    let (status, body) = fis(
        router,
        "POST",
        "/experiments",
        Some(json!({
            "clientToken": format!("start-{}", case.replace(' ', "-")),
            "experimentTemplateId": template_id
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartExperiment expected 200, got {status}: {body}"
    );
    body["experiment"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no experiment id in {body}"))
        .to_string()
}

/// The status `GetExperiment` reports for `id`.
async fn experiment_status(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let (status, body) = fis(router, "GET", &format!("/experiments/{id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetExperiment expected 200, got {status}: {body}"
    );
    body["experiment"]["state"]["status"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Poll `id` until it reports one of `wanted`, and answer the status it reached.
async fn poll_for_status(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    wanted: &[&str],
    budget: Duration,
) -> String {
    let deadline = Instant::now() + budget;
    loop {
        let status = experiment_status(router, case, id).await;
        if wanted.contains(&status.as_str()) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the experiment to reach one of {wanted:?} within \
             {budget:?}, it is {status:?}"
        );
        tokio::time::sleep(INTERVAL).await;
    }
}

/// One row: the `parameters` the action carries and whether a read of the targeted stream is
/// refused while it runs.
struct Row {
    case: &'static str,
    /// The `duration` the action asks for.
    duration: &'static str,
    /// The `percentage` of the calls it affects, or `None` for an action that states none.
    percentage: Option<&'static str>,
    /// Whether a read of the targeted stream is refused while the action runs.
    refused: bool,
}

/// The rows the rule is asserted over. See the suite docs for what they span.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded case.
            case: "the whole share for a minute",
            duration: "PT1M",
            percentage: Some("100"),
            refused: true,
        },
        Row {
            // The `percentage` parameter is optional, and an action that states none affects
            // every read it names.
            case: "no share stated",
            duration: "PT5M",
            percentage: None,
            refused: true,
        },
        Row {
            // A share of none: the action runs, and no read is affected by it.
            case: "a share of none",
            duration: "PT1M",
            percentage: Some("0"),
            refused: false,
        },
    ]
}

/// The `parameters` a row's action carries.
fn parameters(row: &Row) -> Value {
    let mut parameters = json!({ "duration": row.duration });
    if let Some(percentage) = row.percentage {
        parameters["percentage"] = json!(percentage);
    }
    parameters
}

/// Assert that a read of `name` is served and serves the record the stream holds.
async fn assert_served(router: &MultiServiceRouter, case: &str, who: &str, name: &str) {
    let read = read_once(router, case, name).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected the read of {who} to be served, got {} with code {:?} and \
         message {:?}",
        read.status, read.code, read.message
    );
    assert_eq!(
        read.records, 1,
        "case {case:?}: expected the read of {who} to serve its one record, got {}",
        read.records
    );
}

#[tokio::test]
async fn a_running_stream_fault_refuses_the_targeted_reads_and_only_those() {
    let router = emulator();
    let targeted_arn = seeded_stream(&router, "setup", TARGETED_STREAM).await;
    seeded_stream(&router, "setup", SPARED_STREAM).await;

    for row in rows() {
        let case = row.case;
        // The BASELINE: before any experiment runs, both streams serve their record.
        assert_served(&router, case, "the targeted stream", TARGETED_STREAM).await;
        assert_served(&router, case, "the untargeted stream", SPARED_STREAM).await;

        let template_id = create_template(&router, case, &targeted_arn, parameters(&row)).await;
        let experiment_id = start_experiment(&router, case, &template_id).await;
        poll_for_status(&router, case, &experiment_id, &["running"], CONDITION_BUDGET).await;

        if row.refused {
            // The fault is live from the instant the run's plan started the action, which is
            // a condition to look again for rather than a span to wait out.
            let deadline = Instant::now() + CONDITION_BUDGET;
            let refusal = loop {
                let read = read_once(&router, case, TARGETED_STREAM).await;
                if read.status != 200 {
                    break read;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: expected the read of the targeted stream to be refused \
                     within {CONDITION_BUDGET:?}, it served {} records",
                    read.records
                );
                tokio::time::sleep(INTERVAL).await;
            };
            assert_eq!(
                (
                    refusal.status,
                    refusal.code.as_str(),
                    refusal.message.as_str()
                ),
                (400, EXPIRED_ITERATOR_CODE, EXPIRED_ITERATOR_MESSAGE),
                "case {case:?}: expected the targeted read to be answered 400 \
                 {EXPIRED_ITERATOR_CODE} {EXPIRED_ITERATOR_MESSAGE:?}, got {} {:?} {:?}",
                refusal.status,
                refusal.code,
                refusal.message
            );
            // The stream the action does not target keeps serving while the fault is live
            // — and `read_once` obtains a fresh iterator through `GetShardIterator` on the
            // TARGETED stream above, which is served too, or it could not have read at all.
            assert_served(&router, case, "the untargeted stream", SPARED_STREAM).await;
        } else {
            // A share of none affects no read: the action is running, and the targeted
            // stream serves its record exactly as before.
            assert_served(&router, case, "the targeted stream", TARGETED_STREAM).await;
        }

        // Nothing is stopped: the run ends on its own clock, and the fault ends with it.
        let reached = poll_for_status(
            &router,
            case,
            &experiment_id,
            &["completed", "stopped", "failed"],
            TERMINAL_BUDGET,
        )
        .await;
        assert_eq!(
            reached, "completed",
            "case {case:?}: expected the run to end completed, got {reached:?}"
        );
        let deadline = Instant::now() + CONDITION_BUDGET;
        loop {
            let read = read_once(&router, case, TARGETED_STREAM).await;
            if read.status == 200 {
                assert_eq!(
                    read.records, 1,
                    "case {case:?}: expected the recovered read to serve the stream's one \
                     record, got {}",
                    read.records
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the targeted stream to serve its records again once \
                 the run ended, it answered {} {:?}",
                read.status,
                read.code
            );
            tokio::time::sleep(INTERVAL).await;
        }
    }
}

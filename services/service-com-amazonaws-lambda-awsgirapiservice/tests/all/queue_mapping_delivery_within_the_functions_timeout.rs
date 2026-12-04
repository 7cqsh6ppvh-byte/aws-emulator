// SPDX-License-Identifier: CC0-1.0

//! What a queue mapping's delivery costs the FUNCTION'S OWN `Timeout`: the role is written
//! with IAM's own operations, the deployment package is a real .zip a client uploads, the poll
//! passes are the production loop's, and the handler's own work is the one AWS SDK call a
//! queue-driven handler usually makes.
//!
//! The RULE pinned here: **`Timeout` is "the amount of time (in seconds) that Lambda allows a
//! function to run before stopping it. The default is 3 seconds"
//! (`CreateFunctionRequest$Timeout`), and that span is the HANDLER's own — standing the
//! execution environment up and reading the package's module are not the function's doing — so
//! a mapping hands a message to a handler that makes one SDK call and the handler is DECIDED
//! inside that span, whatever `Timeout` the function carries: the message is handed over ONCE
//! (`ApproximateReceiveCount` 1), the mapping deletes it, and the queue drains. A run the
//! emulator's own overhead pushed past the span would be stopped instead, the batch would be
//! kept, and the queue's `VisibilityTimeout` would hand the same message over again — a second
//! attempt a client sees as a delivery that took tens of seconds.**
//!
//! What this adds to the suites beside it:
//! [`crate::queue_mapping_gate_over_its_reported_objects`] drives the same wiring, with the
//! same reporting handler, for a function whose `Timeout` is well past what the handler needs,
//! and varies what is waiting when the gate opens; [`crate::environment_setup_span`] pins that
//! the setup of an execution environment is charged to neither phase, read through `Invoke`'s
//! own report. Only here is the span a POLLED delivery is decided inside read through the
//! attempt the queue counted, over the `Timeout` values a function may carry — including the
//! one a `CreateFunction` that states none gets.
//!
//! The rows differ along what the rule generalises over: the `Timeout` the function carries —
//! none at all (the model's own default), the smallest the model allows, and one well past what
//! the handler needs — and how many messages are waiting. Every wait is on a CONDITION with a
//! generous deadline, so a loaded host delays a row instead of weakening it.
//!
//! The suite RUNS a handler, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_bucket_failure_destination::elements;
use crate::event_source_mapping_role_access::{allow, form_encode, given_role};
use crate::event_source_mappings::{
    await_function_active, call, create_queue, given_enabled_mapping, queue_message_counts,
    router_on, send_message, LOOK_AGAIN, RUNNING_HANDLER, RUNNING_RUNTIME,
};
use crate::s3_package_source::{s3_ok, s3_request};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The key prefix the handler writes every record it is handed under, interpolated into the
/// handler's own source below so the keys a row LISTS and the keys the handler WRITES cannot
/// drift apart.
const REPORT_PREFIX: &str = "attempts/";

/// Where [`REPORT_PREFIX`] goes in that source.
const PREFIX_PLACEHOLDER: &str = "PREFIX_PLACEHOLDER";

/// The environment variable the handler reads the bucket it reports into from, interpolated
/// into the handler's own source for the same reason the prefix is.
const REPORT_BUCKET: &str = "REPORT_BUCKET";

/// Where [`REPORT_BUCKET`] goes in that source.
const BUCKET_PLACEHOLDER: &str = "BUCKET_PLACEHOLDER";

/// What `Timeout` a function that states none carries, from the member's own documentation:
/// "The amount of time (in seconds) that Lambda allows a function to run before stopping it.
/// The default is 3 seconds".
const DEFAULT_TIMEOUT: i64 = 3;

/// The smallest `Timeout` the model allows, from `Timeout`'s own range.
const SMALLEST_TIMEOUT: i64 = 1;

/// How long an observation of work the emulator owes — a batch polled, a handler run, an
/// object written — waits before the row fails. Generous: a row fails only when the work did
/// not happen at all.
const BUDGET: Duration = Duration::from_secs(90);

/// The attempt the queue counts for a message it has handed over ONCE, as the record's own
/// `attributes.ApproximateReceiveCount` reports it.
const FIRST_ATTEMPT: &str = "1";

/// The handler every row runs: for each record of the event it is handed it writes ONE object
/// carrying that record's body and the delivery count the queue reports for it, with one AWS
/// SDK call of its own — the work a queue-driven handler does, and the work whose span the
/// function's `Timeout` bounds.
const REPORTING_HANDLER: &str = r#"
import json
import os

import boto3


def lambda_handler(event, context):
    client = boto3.client("s3")
    bucket = os.environ["BUCKET_PLACEHOLDER"]
    written = []
    for record in event["Records"]:
        attempt = record["attributes"]["ApproximateReceiveCount"]
        key = "PREFIX_PLACEHOLDER" + record["messageId"] + "-" + attempt
        client.put_object(
            Bucket=bucket,
            Key=key,
            Body=json.dumps({"body": record["body"], "attempt": attempt}).encode("utf-8"),
        )
        written.append(key)
    return {"written": written}
"#;

/// [`REPORTING_HANDLER`] with the names this suite owns interpolated into it, which is what a
/// row uploads.
fn reporting_source() -> String {
    REPORTING_HANDLER
        .replace(PREFIX_PLACEHOLDER, REPORT_PREFIX)
        .replace(BUCKET_PLACEHOLDER, REPORT_BUCKET)
}

/// Lambda over the SAME engine as Amazon SQS, IAM, the token service and Amazon S3, the shape
/// `core/router/src/lib.rs` mounts them in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// The statements of the execution role every row runs under: the three calls Lambda makes to
/// consume a queue on the function's behalf on THIS queue alone, and the one write the handler
/// itself makes, on the objects of THIS bucket alone.
fn consumer_statements(queue_arn: &str, bucket: &str) -> Value {
    json!([
        allow(
            "sqs",
            &["ReceiveMessage", "DeleteMessage", "GetQueueAttributes"],
            queue_arn,
        ),
        allow("s3", &["PutObject"], &format!("arn:aws:s3:::{bucket}/*")),
    ])
}

/// Create the function `name` out of a real .zip deployment package holding
/// [`REPORTING_HANDLER`], carrying the `Timeout` the row states (and none at all where it
/// states none), wait until it reports `Active`, and answer the `Timeout` the function itself
/// reports.
async fn given_reporting_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    bucket: &str,
    timeout: Option<i64>,
) -> i64 {
    let mut request = json!({
        "FunctionName": name,
        "Role": role_arn,
        "Runtime": RUNNING_RUNTIME,
        "Handler": RUNNING_HANDLER,
        "Environment": { "Variables": { REPORT_BUCKET: bucket } },
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD
                .encode(crate::synchronous_invoke_run::package(&reporting_source())),
        },
    });
    if let Some(timeout) = timeout {
        request["Timeout"] = json!(timeout);
    }
    let created = call(router, "POST", FUNCTIONS_URI, &request).await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction {name:?} to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
    let read = call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &Value::Null,
    )
    .await;
    read.json()["Timeout"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: the function reports no Timeout: {}", read.text()))
}

/// Every key Amazon S3 holds under [`REPORT_PREFIX`] in `bucket`, as a client's own
/// `ListObjectsV2` reports them.
async fn reported_keys(router: &MultiServiceRouter, case: &str, bucket: &str) -> Vec<String> {
    let answer = s3_request(
        router,
        "GET",
        &format!(
            "/{bucket}?list-type=2&prefix={}",
            form_encode(REPORT_PREFIX)
        ),
        &[],
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: expected ListObjectsV2 on {bucket:?} to answer 200, got {} {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    let document = String::from_utf8_lossy(&answer.body).to_string();
    elements(&document, "Key")
}

/// What the reports in `bucket` say the handler was handed: for each message BODY, the attempts
/// an invocation was made for, read through Amazon S3's own `GetObject` so what is counted is
/// what the handler really wrote.
async fn reported_attempts(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut counted: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for key in reported_keys(router, case, bucket).await {
        let answer = s3_request(router, "GET", &format!("/{bucket}/{key}"), &[]).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected GetObject {key:?} to answer 200, got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let text = String::from_utf8_lossy(&answer.body).to_string();
        let report: Value = serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("case {case:?}: {key:?} is not a report: {text} ({error})")
        });
        let body = report["body"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the report {key:?} carries no body: {report}"))
            .to_string();
        let attempt = report["attempt"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the report {key:?} carries no attempt: {report}")
            })
            .to_string();
        counted.entry(body).or_default().insert(attempt);
    }
    counted
}

/// Read the bucket until every body in `wanted` has been reported, answering what the reports
/// then say.
async fn awaited_reports(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    wanted: &[&str],
) -> BTreeMap<String, BTreeSet<String>> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = reported_attempts(router, case, bucket).await;
        if wanted.iter().all(|body| reported.contains_key(*body)) {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the mapping to hand the handler {wanted:?}, the bucket \
             holds reports for {reported:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Read the source queue until it holds nothing at all, which is what a mapping that consumed
/// every message it was handed leaves behind.
async fn awaited_drain(router: &MultiServiceRouter, case: &str, url: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let counts = queue_message_counts(router, case, url).await;
        if counts == (0, 0, 0) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the mapping to delete every message it processed, the \
             queue reports {counts:?} as (visible, in flight, delayed)"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: the `Timeout` the function states (none where it states none), the `Timeout` it
/// must then report, and the bodies sent to its mapping's queue.
struct Row {
    case: &'static str,
    /// What `CreateFunction` states as the function's `Timeout`, or `None` for a create that
    /// states none at all.
    stated_timeout: Option<i64>,
    /// The `Timeout` the function reports back, which is the span its handler is decided
    /// inside.
    reported_timeout: i64,
    /// The bodies sent to the queue the mapping polls.
    bodies: &'static [&'static str],
}

/// RULE: a mapping hands a message to a handler that makes one AWS SDK call and that handler is
/// decided inside the function's own `Timeout`, whatever `Timeout` it carries — so the message
/// is handed over once, is deleted, and the queue drains.
#[tokio::test]
async fn a_polled_handler_is_decided_inside_the_functions_own_timeout() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let rows = [
        Row {
            case: "no Timeout stated at all",
            stated_timeout: None,
            reported_timeout: DEFAULT_TIMEOUT,
            bodies: &["default-timeout-one"],
        },
        Row {
            case: "the smallest Timeout the model allows",
            stated_timeout: Some(SMALLEST_TIMEOUT),
            reported_timeout: SMALLEST_TIMEOUT,
            bodies: &["smallest-timeout-one", "smallest-timeout-two"],
        },
        Row {
            case: "a Timeout well past what the handler needs",
            stated_timeout: Some(30),
            reported_timeout: 30,
            bodies: &["ample-timeout-one"],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = emulator();
        let bucket = format!("timeout-attempts-{index}");
        s3_ok(&router, case, "PUT", &format!("/{bucket}"), &[]).await;
        let (source_url, source_arn) = create_queue(
            &router,
            case,
            &format!("timeout-attempts-source-{index}"),
            &json!({}),
        )
        .await;
        let role = given_role(
            &router,
            case,
            &format!("timeout-attempts-role-{index}"),
            Some(consumer_statements(&source_arn, &bucket)),
        )
        .await;
        let function = format!("timeout-attempts-reporter-{index}");
        let reported = given_reporting_function(
            &router,
            case,
            &function,
            &role,
            &bucket,
            row.stated_timeout,
        )
        .await;
        assert_eq!(
            reported, row.reported_timeout,
            "case {case:?}: expected the function to report Timeout {}, got {reported}",
            row.reported_timeout
        );

        let _uuid = given_enabled_mapping(
            &router,
            case,
            &json!({
                "FunctionName": function,
                "EventSourceArn": source_arn,
                "BatchSize": 1,
                "Enabled": true,
            }),
        )
        .await;

        for body in row.bodies {
            send_message(&router, case, &source_url, body, None).await;
        }
        let delivered = awaited_reports(&router, case, &bucket, row.bodies).await;
        let expected: BTreeSet<String> = row.bodies.iter().map(|body| (*body).to_string()).collect();
        assert_eq!(
            delivered.keys().cloned().collect::<BTreeSet<String>>(),
            expected,
            "case {case:?}: expected the mapping to have the handler report every message it \
             was sent and nothing else, the bucket holds reports for {delivered:?}"
        );
        for (body, attempts) in &delivered {
            assert_eq!(
                attempts.iter().cloned().collect::<Vec<String>>(),
                vec![FIRST_ATTEMPT.to_string()],
                "case {case:?}: the handler of a function carrying Timeout {} is decided \
                 inside it, so {body:?} is handed over on its first attempt alone, the bucket \
                 holds attempts {attempts:?} for it",
                row.reported_timeout
            );
        }
        awaited_drain(&router, case, &source_url).await;
    }
}

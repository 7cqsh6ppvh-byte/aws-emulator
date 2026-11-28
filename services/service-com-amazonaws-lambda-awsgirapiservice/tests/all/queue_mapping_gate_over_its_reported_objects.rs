// SPDX-License-Identifier: CC0-1.0

//! `Enabled` as the DELIVERY GATE of an Amazon SQS event source mapping, read through the
//! EFFECT the mapped function's own handler has in a third service: the role is written with
//! IAM's own operations, the deployment package is a real .zip a client uploads, the poll
//! passes are the production loop's, and every observation is a client read of Amazon S3, of
//! the source queue, or of Lambda's own `GetEventSourceMapping`.
//!
//! The RULE pinned here: **"when true, the event source mapping is active. When false, Lambda
//! pauses polling and invocation" (`CreateEventSourceMapping$Enabled`, which
//! `UpdateEventSourceMapping` carries too) — so a mapping reporting `Enabled` over a queue
//! reads that queue on its own and hands every message waiting there to its function, at most
//! `BatchSize` records per invocation, and the invocation's OWN downstream effects really
//! happen; the same mapping reporting `Disabled` takes nothing out of the queue, so a message
//! sent meanwhile stays waiting there with no effect of its own; and enabled again it hands
//! over exactly the messages it withheld.**
//!
//! What this adds to the suites beside it, named so the delta is checkable:
//! [`crate::queue_mapping_name_form_delivery_gate`] already drives this gate under a role
//! written with IAM's own operations and a real `python3.12` .zip, varying the NAME FORM the
//! create used, with the delivery observed on a second QUEUE the handler writes;
//! [`crate::event_source_mapping_pause_and_resume_delivery`] drives it over the role constant
//! these suites share with no IAM mounted; [`crate::queue_mapping_relay_under_its_written_role`]
//! pins ONE delivery under that written role and the delete that stops polling; and
//! `core/router/tests/all/lambda_sqs_mapping_enabled_gate_on_a_started_emulator.rs` pins it
//! against the emulator a client STARTS, for one wiring deployed by CloudFormation. Two things
//! are reached only here: the handler's effect in a THIRD service — the objects it writes into
//! Amazon S3 with its own SDK call, so a batch that was handed over but whose handler could not
//! do its work fails here, where a sink the mapped function's own service owns would not show
//! it — and what is WAITING when the gate opens, varied across the rows.
//!
//! The rows differ along what the rule generalises over: how many records one batch may hold
//! (`BatchSize`), how many messages are waiting when the gate opens, and whether what is
//! waiting fits in one batch or has to be handed over in several. Every wait is on a
//! CONDITION with a generous deadline, and the absence leg keeps LOOKING over a window of many
//! poll intervals rather than trusting one look, so a loaded host delays a row instead of
//! weakening it.
//!
//! The suite RUNS a handler, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::POLL_INTERVAL;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_bucket_failure_destination::elements;
use crate::event_source_mapping_pause_and_resume_delivery::set_enabled;
use crate::event_source_mapping_role_access::{allow, form_encode, given_role};
use crate::event_source_mappings::{
    await_function_active, call, create_queue, get_mapping, given_enabled_mapping,
    queue_message_counts, router_on, send_message, LOOK_AGAIN, RUNNING_HANDLER, RUNNING_RUNTIME,
    STATE_ENABLED,
};
use crate::s3_package_source::{s3_ok, s3_request};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The key prefix the handler writes every record it is handed under, interpolated into the
/// handler's own source below so the keys a row LISTS and the keys the handler WRITES cannot
/// drift apart.
const REPORT_PREFIX: &str = "reports/";

/// Where [`REPORT_PREFIX`] goes in that source.
const PREFIX_PLACEHOLDER: &str = "PREFIX_PLACEHOLDER";

/// The function's own `Timeout`, in seconds, under the queue's default `VisibilityTimeout` of
/// 30: Lambda takes a queue mapping only while the queue hides a message for at least as long
/// as the function may run.
const FUNCTION_TIMEOUT: i64 = 10;

/// How long an observation of work the emulator owes — a batch polled, a handler run, an
/// object written — waits before the row fails. Generous: a row fails only when the work did
/// not happen at all.
const BUDGET: Duration = Duration::from_secs(90);

/// How long the absence leg keeps looking once the mapping reports `Disabled` and the messages
/// are waiting on the queue: taken from the poller's own interval, as
/// [`crate::queue_mapping_relay_under_its_written_role`] takes it, so the window stays several
/// passes wide if that interval ever changes and a delivery the rule forbids has every chance
/// to appear.
const QUIET_WINDOW: Duration = POLL_INTERVAL.saturating_mul(8);

/// The environment variable the handler reads the bucket it reports into from, interpolated
/// into the handler's own source for the same reason the prefix is.
const REPORT_BUCKET: &str = "REPORT_BUCKET";

/// Where [`REPORT_BUCKET`] goes in that source.
const BUCKET_PLACEHOLDER: &str = "BUCKET_PLACEHOLDER";

/// The handler every row runs: for each record of the event it is handed it writes ONE object
/// carrying that record's body, keyed by the record's own `messageId` and the delivery count
/// the queue reports for it — so an invocation that happened leaves an object naming the
/// message it was handed, and one that did not leaves nothing.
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
/// `core/router/src/lib.rs` mounts them in: the queue the mapping polls is the one Amazon SQS
/// holds, the role it polls as is the one IAM holds, and the objects the handler writes are
/// the ones a client reads back out of Amazon S3.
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
/// consume a queue on the function's behalf — the set AWS's own
/// `AWSLambdaSQSQueueExecutionRole` grants — on THIS queue alone, and the one write the
/// handler itself makes, on the objects of THIS bucket alone. Nothing else: a delivery or a
/// report that needed any further grant would not happen here.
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

/// Create the function `name`, running as `role_arn`, out of a real .zip deployment package
/// holding [`REPORTING_HANDLER`], and wait until it reports `Active`.
async fn given_reporting_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    bucket: &str,
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNNING_RUNTIME,
            "Handler": RUNNING_HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Environment": { "Variables": { REPORT_BUCKET: bucket } },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(crate::synchronous_invoke_run::package(&reporting_source())),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction {name:?} to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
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

/// What the reports in `bucket` say the handler was handed: how many objects carry each
/// message BODY, read through Amazon S3's own `GetObject` so what is counted is what the
/// handler really wrote.
async fn reported_bodies(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
) -> BTreeMap<String, usize> {
    let mut counted: BTreeMap<String, usize> = BTreeMap::new();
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
        let report: Value = serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("case {case:?}: {key:?} is not a report: {text} ({error})"));
        let body = report["body"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the report {key:?} carries no body: {report}"))
            .to_string();
        *counted.entry(body).or_default() += 1;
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
) -> BTreeMap<String, usize> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reported = reported_bodies(router, case, bucket).await;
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

/// Read the bucket over a window of many poll intervals, failing as soon as any body in
/// `forbidden` is reported.
async fn no_reports_for(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    forbidden: &[&str],
) {
    let until = Instant::now() + QUIET_WINDOW;
    loop {
        let reported = reported_bodies(router, case, bucket).await;
        for body in forbidden {
            assert!(
                !reported.contains_key(*body),
                "case {case:?}: a paused mapping invokes nothing, so nothing may be reported \
                 for {body:?}, the bucket holds reports for {reported:?}"
            );
        }
        if Instant::now() >= until {
            return;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Read the source queue until it holds nothing at all, which is what a mapping that consumed
/// every message it was handed leaves behind.
///
/// A batch leaving the queue is the START of a processing attempt: the mapping deletes what it
/// processed once the invocation it handed the batch over to has been decided, which is a span
/// no caller controls, so this is a condition to wait for rather than a reading to take at an
/// instant of the suite's own choosing.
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

/// Read the source queue until `waiting` messages are WAITING on it and none has been taken,
/// failing the moment a message goes in flight: a paused mapping takes nothing, so no reading
/// of this queue may ever show a consumer holding one.
async fn awaited_waiting(router: &MultiServiceRouter, case: &str, url: &str, waiting: u32) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let counts = queue_message_counts(router, case, url).await;
        assert_eq!(
            (counts.1, counts.2),
            (0, 0),
            "case {case:?}: a paused mapping polls nothing, so no message may be in flight or \
             delayed, the queue reports {counts:?} as (visible, in flight, delayed)"
        );
        if counts.0 == waiting {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {waiting} message(s) waiting on the paused mapping's \
             queue, it reports {counts:?} as (visible, in flight, delayed)"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Which message bodies the reports in a bucket account for.
///
/// WHICH bodies and not how many objects each has: one report object per record is what the
/// handler writes, and a batch whose attempt is still undecided when the queue's own
/// `VisibilityTimeout` lapses is handed over again — the queue's rule, not this one's — so a
/// second object for a body is not a divergence of the gate this suite is about. That a message
/// is handed over ONCE per delivery is pinned by
/// [`crate::event_source_mapping_processing_visibility`].
fn reported_set(reported: &BTreeMap<String, usize>) -> BTreeSet<String> {
    reported.keys().cloned().collect()
}

/// The bodies a row sent, as a set to compare a reading against.
fn expected_set(bodies: &[&str]) -> BTreeSet<String> {
    bodies.iter().map(|body| (*body).to_string()).collect()
}

/// One row: the batch the mapping asks for, what is sent while it polls, and what is sent
/// while it is paused.
struct Row {
    case: &'static str,
    /// How many records one invocation may be handed.
    batch_size: i64,
    /// The bodies sent while the mapping reports `Enabled` — the calibration of the row: an
    /// absence measured against a pipeline that delivers nothing would prove nothing.
    while_enabled: &'static [&'static str],
    /// The bodies sent while it reports `Disabled`.
    while_paused: &'static [&'static str],
}

/// RULE: a mapping reporting `Enabled` hands every message on its queue to its function, whose
/// own effects really happen; one reporting `Disabled` takes nothing out of the queue; and
/// enabled again it hands over exactly what it withheld.
#[tokio::test]
async fn a_queue_mappings_enabled_setting_gates_the_effect_its_handler_has() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let rows = [
        Row {
            case: "one record per batch",
            batch_size: 1,
            while_enabled: &["calibration-one"],
            while_paused: &["withheld-one"],
        },
        Row {
            case: "a batch larger than what is waiting",
            batch_size: 10,
            while_enabled: &["calibration-first", "calibration-second"],
            while_paused: &["withheld-first", "withheld-second"],
        },
        Row {
            case: "more waiting than one batch holds",
            batch_size: 1,
            while_enabled: &["calibration-alone"],
            while_paused: &["withheld-a", "withheld-b", "withheld-c"],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = emulator();
        let bucket = format!("mapping-gate-reports-{index}");
        s3_ok(&router, case, "PUT", &format!("/{bucket}"), &[]).await;
        let (source_url, source_arn) =
            create_queue(&router, case, &format!("mapping-gate-source-{index}"), &json!({})).await;
        let role = given_role(
            &router,
            case,
            &format!("mapping-gate-role-{index}"),
            Some(consumer_statements(&source_arn, &bucket)),
        )
        .await;
        let function = format!("mapping-gate-reporter-{index}");
        given_reporting_function(&router, case, &function, &role, &bucket).await;

        let uuid = given_enabled_mapping(
            &router,
            case,
            &json!({
                "FunctionName": function,
                "EventSourceArn": source_arn,
                "BatchSize": row.batch_size,
                "Enabled": true,
            }),
        )
        .await;

        // The gate open: every message waiting on the queue reaches the running handler, whose
        // own write into Amazon S3 is what a client reads — and the mapping deletes what it
        // processed, so the queue drains.
        for body in row.while_enabled {
            send_message(&router, case, &source_url, body, None).await;
        }
        let delivered = awaited_reports(&router, case, &bucket, row.while_enabled).await;
        assert_eq!(
            reported_set(&delivered),
            expected_set(row.while_enabled),
            "case {case:?}: expected the polling mapping to have the handler report every \
             message it was sent and nothing else, the bucket holds reports for {delivered:?}"
        );
        awaited_drain(&router, case, &source_url).await;

        // The gate shut: the messages sent now stay WAITING on the queue — no consumer took
        // them, so none is in flight — and nothing is reported for them.
        set_enabled(&router, case, &uuid, false).await;
        for body in row.while_paused {
            send_message(&router, case, &source_url, body, None).await;
        }
        let waiting = u32::try_from(row.while_paused.len()).expect("a row sends few messages");
        awaited_waiting(&router, case, &source_url, waiting).await;
        no_reports_for(&router, case, &bucket, row.while_paused).await;

        // The gate open again: exactly the withheld messages are handed over, and nothing
        // outside the two sets was ever reported.
        set_enabled(&router, case, &uuid, true).await;
        let resumed = awaited_reports(&router, case, &bucket, row.while_paused).await;
        let expected: BTreeSet<String> = expected_set(row.while_enabled)
            .union(&expected_set(row.while_paused))
            .cloned()
            .collect();
        assert_eq!(
            reported_set(&resumed),
            expected,
            "case {case:?}: expected the resumed mapping to have the handler report the \
             withheld messages and nothing outside what was sent, the bucket holds reports for \
             {resumed:?}"
        );
        // Nothing is left on the queue: the resumed mapping DELETED what its invocations
        // processed, which is a decision the attempt records once the invocation it handed the
        // batch to has been decided — so it is waited for, like every other observation here.
        awaited_drain(&router, case, &source_url).await;

        // And the mapping a client reads back is the one that did it.
        let read = get_mapping(&router, &uuid).await;
        assert_eq!(
            read.string("State").as_deref(),
            Some(STATE_ENABLED),
            "case {case:?}: expected the resumed mapping to report its state, got {}",
            read.text()
        );
        assert_eq!(
            read.json()["BatchSize"],
            json!(row.batch_size),
            "case {case:?}: expected the mapping to report the batch it was created with, got {}",
            read.text()
        );
    }
}

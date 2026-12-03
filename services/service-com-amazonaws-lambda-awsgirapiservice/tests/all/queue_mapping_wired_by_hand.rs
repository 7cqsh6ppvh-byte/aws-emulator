// SPDX-License-Identifier: CC0-1.0

//! An Amazon SQS queue wired to a function BY HAND — each resource created through its own
//! control plane, in the defaults a client that states nothing gets — and what the mapping's
//! DELETE leaves behind.
//!
//! RULE: a mapping reporting `Enabled` over a queue reads that queue itself and invokes the
//! mapped function with the `Records` envelope of the batch it took, deleting from the queue
//! every message the invocation processed — whatever its execution role was granted BY, and
//! whatever the create left to default — and from the instant `DeleteEventSourceMapping` is
//! accepted that mapping reads nothing more: a message sent afterwards is neither handed to the
//! function nor taken out of the queue, and the mapping stops being one a further call may act
//! on (`UpdateEventSourceMapping` answers the modelled `ResourceNotFoundException`, HTTP 404,
//! and the clock then removes the record, so `GetEventSourceMapping` answers it too).
//! ("`CreateEventSourceMapping` creates a mapping between an event source and an Lambda
//! function. Lambda reads items from the event source and invokes the function";
//! "`Enabled` — when true, the event source mapping is active. When false, Lambda pauses
//! polling and invocation"; "when you delete an event source mapping, it enters a `Deleting`
//! state and might not be completely deleted for several seconds".)
//!
//! What is reached HERE and in no sibling suite is the WIRING a client builds call by call, the
//! way an `aws` CLI sequence does: the queues created with their DEFAULT attributes, the
//! execution role written through IAM's own `CreateRole`/`PutRolePolicy`/`AttachRolePolicy`, and
//! the function created from a real .zip deployment package with NO `Timeout` of its own — so
//! the handler runs in the default this create takes. The sibling suites wire the same pair
//! through other means and look at other halves of it: `sqs_event_source_handler_run` at what a
//! partial-batch report leaves on the queue, `sqs_filter_criteria_background_poller` at what
//! criteria admit, `event_source_mapping_deletion` at the record a delete leaves (with no
//! delivery at all), and `event_source_mapping_role_access` at which grants let the pair be
//! wired in the first place.
//!
//! The rows differ along what the rule generalises over: HOW the execution role is granted (by
//! attaching the policies AWS publishes for a queue-triggered function, or by one inline
//! least-privilege document naming the three queue reads on this source and the one send on
//! this sink and nothing else — not even a logs grant), whether the function states a `Timeout`
//! at all, how many messages one batch may hold, how many are waiting, and what their bodies
//! are (plain text, a JSON document, non-ASCII text).
//!
//! Nothing here waits out a span of its own choosing: every wait is for a CONDITION with a
//! generous deadline, so a loaded host delays a row instead of failing it. The absence leg
//! keeps LOOKING over a quiet window rather than trusting one look — nothing should be reading
//! the queue then, so a delivery the rule forbids has every chance to show up.
//!
//! The suite RUNS handlers, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{
    allow, given_role_with, BASIC_EXECUTION_POLICY, QUEUE_EXECUTION_POLICY,
    QUEUE_FULL_ACCESS_POLICY, QUEUE_READS,
};
use crate::event_source_mappings::{
    await_function_active, await_mapping_state, call, call_sqs, create_mapping, create_queue,
    forwarded_records, get_mapping, queue_held, router_with_queues_and_iam, send_message,
    taken_bodies, RESULTS_QUEUE_URL, RUNNING_HANDLER, RUNNING_RUNTIME, STATE_ENABLED,
};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound (`POST /2015-03-31/functions`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the mapping collection, and one mapping of it, are bound.
const MAPPINGS_URI: &str = "/2015-03-31/event-source-mappings";

/// The `State` a delete moves a mapping into
/// (`EventSourceMappingConfiguration$State`: "Deleting").
const STATE_DELETING: &str = "Deleting";

/// The modelled error a mapping this account no longer holds for acting on is refused with, and
/// the whole of the sentence that error class carries — it interpolates nothing of the request.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
/// See [`RESOURCE_NOT_FOUND`].
const NOT_FOUND_MESSAGE: &str = "The resource you requested does not exist.";

/// The `eventSource` every record of a queue-sourced event carries.
const EVENT_SOURCE: &str = "aws:sqs";

/// How long a row gives the mapping's own poller to relay what its queue holds, the source to
/// drain, and the removal the delete owes to happen. Patience rather than a weakened
/// expectation: every assertion below is unchanged by it.
const BUDGET: Duration = Duration::from_secs(60);

/// How long between two looks while waiting for one of those conditions.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long the absence leg keeps looking once the mapping is gone: several poll intervals of a
/// mapping that still had a poller, so a delivery the rule forbids has every chance to appear.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// The body sent once the mapping has been deleted, which nothing may relay.
const AFTER_THE_DELETE: &str = "sent-after-the-delete";

/// The handler every row's function runs: it forwards each record it was handed, verbatim, to
/// the queue its environment names — so a record read back off that queue is a record a running
/// handler was really given, and a body missing from it is one no invocation was made for.
///
/// The client is built at module scope, which is where a managed runtime's handler builds one:
/// that work belongs to the initialisation of the execution environment rather than to the
/// handler's own span, which is what a function created with no `Timeout` of its own runs in.
const RELAY_HANDLER: &str = r#"
import json
import os

import boto3

QUEUES = boto3.client("sqs")
SINK_URL = os.environ["RESULTS_QUEUE_URL"]


def lambda_handler(event, context):
    relayed = []
    for record in event["Records"]:
        QUEUES.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps(record))
        relayed.append(record["messageId"])
    return {"relayed": relayed}
"#;

/// How the row's execution role is granted what the delivery needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// By ATTACHING the policies AWS publishes for a queue-triggered function, which is how a
    /// client grants one in practice.
    Published,
    /// By one inline document naming the three calls Lambda makes to consume THIS source and
    /// the one call the handler itself makes on THIS sink, and nothing else at all.
    LeastPrivilege,
}

/// One row: how its role is granted, the `Timeout` its function states (`None` for the default
/// a create that states none takes), how many messages one batch may hold, and the bodies
/// waiting on its source queue.
struct Row {
    case: &'static str,
    grant: Grant,
    timeout: Option<i64>,
    batch_size: i64,
    bodies: &'static [&'static str],
}

/// The catalog.
const ROWS: &[Row] = &[
    Row {
        // The wiring a client builds with the published grants and nothing configured: one
        // message per batch, and the function's default `Timeout`.
        case: "the published policies attached, one message per batch, the default Timeout",
        grant: Grant::Published,
        timeout: None,
        batch_size: 1,
        bodies: &["relayed-before-the-delete"],
    },
    Row {
        // The same wiring granted as narrowly as the delivery allows — no logs grant at all —
        // with more messages waiting than one batch may hold.
        case: "a least-privilege inline grant, two messages per batch, three waiting",
        grant: Grant::LeastPrivilege,
        timeout: None,
        batch_size: 2,
        bodies: &[
            "plain-text-body",
            r#"{"order":17,"items":["a","b"]}"#,
            "ünïcödé ⚑ body",
        ],
    },
    Row {
        // A function that states its own `Timeout`, and a batch ceiling above what is waiting.
        case: "a stated Timeout and a batch ceiling above what waits",
        grant: Grant::Published,
        timeout: Some(10),
        batch_size: 10,
        bodies: &["first-of-the-batch", "second-of-the-batch"],
    },
];

/// Create the function `name` running [`RELAY_HANDLER`] as the execution role `role_arn`,
/// stating `timeout` only when the row states one, and wait until it reports `Active`.
///
/// The create goes through this suite rather than through the shared
/// `create_running_function_as` because the `Timeout` member is what one row leaves OUT: the
/// shared creator always states one, and the default a create takes is a configuration no
/// sibling suite drives.
async fn given_relay(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    timeout: Option<i64>,
    sink_url: &str,
) {
    let mut body = json!({
        "FunctionName": name,
        "Role": role_arn,
        "Runtime": RUNNING_RUNTIME,
        "Handler": RUNNING_HANDLER,
        "Environment": { "Variables": { RESULTS_QUEUE_URL: sink_url } },
        "Code": {
            "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(RELAY_HANDLER)),
        },
    });
    if let Some(seconds) = timeout {
        body["Timeout"] = json!(seconds);
    }
    let created = call(router, "POST", FUNCTIONS_URI, &body).await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction {name:?} to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// Every body the sink queue `url` addresses is holding right now, left ON the queue for the
/// next look: `VisibilityTimeout` 0, so what one look saw the next look sees too and this
/// reader consumes nothing the rule is about.
async fn sink_bodies(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let (status, answered) = call_sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10, "VisibilityTimeout": 0 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ReceiveMessage on the sink to answer 200, got {status} \
         {answered}"
    );
    answered["Messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Wait until the source queue `url` addresses holds nothing at all — which is what a batch
/// every invocation processed leaves behind.
async fn await_drained(router: &MultiServiceRouter, case: &str, url: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = queue_held(router, case, url).await;
        if held == 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the messages the invocations processed must be deleted from the \
             source, which still holds {held}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Wait until the mapping `uuid` names is reported as not found, which the clock owes once the
/// delete has been accepted: "it enters a Deleting state and might not be completely deleted
/// for several seconds".
async fn await_removed(router: &MultiServiceRouter, case: &str, uuid: &str) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let read = get_mapping(router, uuid).await;
        if read.status == 404 && read.error_code().contains(RESOURCE_NOT_FOUND) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deleted mapping must come to be reported as not found, got {} {}",
            read.status,
            read.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: a queue mapping wired through each resource's own control plane relays every message
/// its queue holds while it reports `Enabled`, and relays nothing — and takes nothing — once it
/// has been deleted.
#[tokio::test]
async fn a_queue_mapping_wired_by_hand_relays_until_it_is_deleted() {
    let _stream = one_invocation_stream_at_a_time().await;
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let router = router_with_queues_and_iam();
        // The queues as a client that states no attributes gets them.
        let (source_url, source_arn) =
            create_queue(&router, case, &format!("wired-source-{index}"), &json!({})).await;
        let (sink_url, sink_arn) =
            create_queue(&router, case, &format!("wired-sink-{index}"), &json!({})).await;

        let (statements, attached) = match row.grant {
            Grant::Published => (
                None,
                vec![
                    QUEUE_EXECUTION_POLICY,
                    BASIC_EXECUTION_POLICY,
                    QUEUE_FULL_ACCESS_POLICY,
                ],
            ),
            Grant::LeastPrivilege => (
                Some(json!([
                    allow("sqs", &QUEUE_READS, &source_arn),
                    allow("sqs", &["SendMessage"], &sink_arn),
                ])),
                Vec::new(),
            ),
        };
        let role = given_role_with(
            &router,
            case,
            &format!("wired-relay-role-{index}"),
            statements,
            &attached,
        )
        .await;
        let function = format!("wired-relay-fn-{index}");
        given_relay(&router, case, &function, &role, row.timeout, &sink_url).await;

        let created = create_mapping(
            &router,
            &json!({
                "FunctionName": &function,
                "EventSourceArn": &source_arn,
                "BatchSize": row.batch_size,
            }),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: expected CreateEventSourceMapping to answer 202, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

        // The positive leg: every message waiting on the source reaches a running handler,
        // which forwards the record it was handed.
        for body in row.bodies {
            send_message(&router, case, &source_url, body, None).await;
        }
        let relayed = forwarded_records(&router, &sink_url, row.bodies.len(), BUDGET).await;
        for body in row.bodies {
            let Some(record) = relayed.get(*body) else {
                panic!(
                    "case {case:?}: the mapping must hand its function every message its queue \
                     held, so {body:?} must have been relayed; the sink holds {:?}",
                    relayed.keys().collect::<Vec<_>>()
                );
            };
            assert_eq!(
                (
                    record["eventSource"].as_str(),
                    record["eventSourceARN"].as_str(),
                ),
                (Some(EVENT_SOURCE), Some(source_arn.as_str())),
                "case {case:?}: the record must be about this message on this source, got \
                 {record}"
            );
            assert!(
                record["messageId"].as_str().is_some_and(|id| !id.is_empty()),
                "case {case:?}: the record must name the message it is about, got {record}"
            );
        }
        // And what the invocations processed is gone from the queue it came from.
        await_drained(&router, case, &source_url).await;

        // The delete: the mapping answers the record in the state the teardown is in.
        let deleted = call(
            &router,
            "DELETE",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            (deleted.status, deleted.string("State")),
            (202, Some(STATE_DELETING.to_string())),
            "case {case:?}: the delete must answer the mapping as being deleted, got {} {}",
            deleted.status,
            deleted.text()
        );

        // From that instant it is no mapping a further call may act on, and the refusal carries
        // the whole fixed sentence of its class.
        let refused = call(
            &router,
            "PUT",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &json!({ "BatchSize": 2 }),
        )
        .await;
        assert_eq!(
            (
                refused.status,
                refused.error_code().contains(RESOURCE_NOT_FOUND)
            ),
            (404, true),
            "case {case:?}: UpdateEventSourceMapping on the deleted mapping must answer 404 \
             {RESOURCE_NOT_FOUND}, got {} {}",
            refused.status,
            refused.text()
        );
        assert_eq!(
            refused
                .string("Message")
                .or_else(|| refused.string("message"))
                .as_deref(),
            Some(NOT_FOUND_MESSAGE),
            "case {case:?}: that refusal carries the whole sentence of its class, got {}",
            refused.text()
        );
        await_removed(&router, case, &uuid).await;

        // And nothing is read from here on: the message sent now is neither relayed nor taken
        // out of the source, however long this looks.
        send_message(&router, case, &source_url, AFTER_THE_DELETE, None).await;
        let quiet_until = Instant::now() + QUIET_WINDOW;
        loop {
            let arrived = sink_bodies(&router, case, &sink_url).await;
            assert!(
                arrived.is_empty(),
                "case {case:?}: a deleted mapping reads nothing, so nothing further may reach \
                 the sink, got {arrived:?}"
            );
            if Instant::now() >= quiet_until {
                break;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        // The message nothing read is still the queue's to hand over, which is what makes the
        // absence a withholding rather than a loss.
        let waiting = taken_bodies(&router, case, &source_url).await;
        assert_eq!(
            waiting,
            vec![AFTER_THE_DELETE.to_string()],
            "case {case:?}: the message sent after the delete must still be receivable on the \
             source, got {waiting:?}"
        );
    }
}

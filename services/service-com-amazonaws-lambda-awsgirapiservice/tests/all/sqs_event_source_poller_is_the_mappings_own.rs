// SPDX-License-Identifier: CC0-1.0

//! WHO drives an event source mapping on an Amazon SQS queue: nothing a client does.
//!
//! `CreateEventSourceMapping` "creates a mapping between an event source and an Lambda
//! function. Lambda reads items from the event source and invokes the function", and
//! `Enabled` is "when true, the event source mapping is active. When false, Lambda pauses
//! polling and invocation".
//!
//! RULE: a mapping that reports `Enabled` reads its event source and invokes its function with
//! NO client action at all — no call of this service after the one that read its state, and
//! nothing driving its passes — and from the instant a delete is accepted it reads nothing
//! more: a message sent afterwards is neither handed to the function nor taken out of the
//! queue.
//!
//! That is the half of the rule the suites beside this one cannot assert, because they take the
//! store's poll claim and MAKE each pass themselves
//! ([`crate::event_source_mappings::DrivenPolling`]) so that what they read is never a race.
//! Here the passes are the MAPPING's own, exactly as a client gets them: the only calls made
//! between the send and the arrival of the relayed envelope are Amazon SQS's, which is the
//! position of every client that wires a queue to a function and then watches what the handler
//! wrote — a client that makes no call of Lambda at all while it waits, so nothing re-arms a
//! poller for it.
//!
//! Everything is driven over the wire on ONE engine through the services that own the halves:
//! Amazon SQS holds both queues, IAM holds the execution role the poller reads as and the
//! handler sends as, and Lambda holds the function and the mapping. The role is wired BY HAND
//! — the least-privilege inline policy plus the managed execution-role policy a client attaches
//! beside it — which is how a client that does not deploy a template writes one.
//!
//! The rows differ along what the rule generalises over: the `BatchSize` the mapping reads in
//! (one message per batch, and a ceiling above what is waiting), whether the create STATES
//! `Enabled` at all (a client that leaves it out gets the member's documented default), and how
//! many messages are sent before the delete and after it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::execution::{
    HOST_WAIT_CEILING, PERMIT_WAIT,
};
use service_com_amazonaws_lambda_awsgirapiservice::state::sqs_poller::POLL_INTERVAL;
use service_com_amazonaws_lambda_awsgirapiservice::state::EVENT_SOURCE_MAPPING_STATE_DELETING;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{allow, given_role, iam, logs_only, QUEUE_READS};
use crate::event_source_mappings::{
    await_function_active, call, call_sqs, create_queue, get_mapping, queue_message_counts,
    router_on, send_message, LOOK_AGAIN, MAPPINGS_URI, STATE_ENABLED,
};
use crate::synchronous_invoke_run::package;

/// Where `CreateFunction` is bound (`POST /2015-03-31/functions`).
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The runtime the relay is created with, and the module and attribute its package exposes its
/// handler as.
///
/// `pub(crate)` because the sibling suite over the poller's own life across passes
/// (`a_mapping_keeps_polling_after_it_has_delivered`) creates its relay the same way.
pub(crate) const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
pub(crate) const HANDLER: &str = "lambda_function.lambda_handler";

/// The `eventSource` every record of a queue-sourced event carries.
const EVENT_SOURCE: &str = "aws:sqs";

/// The environment variable the relay reads the sink queue's url from.
pub(crate) const SINK_VARIABLE: &str = "SINK_QUEUE_URL";

/// The managed policy a client attaches to a Lambda execution role beside its own grants, as
/// AWS publishes its ARN.
const BASIC_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole";

/// How long this suite waits for work it cannot make happen itself — the function going
/// `Active`, a pass of the mapping's own poller, the handler's run inside it, the removal a
/// delete owes.
///
/// A CEILING on patience taken from what the EMULATOR allows ONE attempt rather than picked
/// here: the wait for a share of this process's run capacity ([`PERMIT_WAIT`]) and the wait for
/// the run's own answer ([`HOST_WAIT_CEILING`]), with room beside them, because a
/// whole-workspace run shares its cores with every other suite. It is patience and not a
/// weakened expectation: every assertion below is unchanged by it.
pub(crate) const WATCH_BUDGET: Duration = PERMIT_WAIT
    .saturating_add(HOST_WAIT_CEILING)
    .saturating_add(Duration::from_secs(30));

/// How many times the absence half LOOKS at a source and a sink nothing may read any more, and
/// how long between those looks: many of the poller's own intervals altogether
/// ([`POLL_INTERVAL`]), so a mapping that was going to read the queue has had pass after pass
/// in which to do it.
const QUIET_LOOKS: usize = 8;

/// The handler every row runs: relay the whole envelope it was handed to the queue its
/// environment names, with the SDK its managed runtime supplies.
///
/// The client is built at module scope, which is where a managed runtime's handler builds it.
fn relay_handler() -> String {
    format!(
        r#"
import json
import os

import boto3

QUEUES = boto3.client("sqs")
SINK_URL = os.environ["{SINK_VARIABLE}"]


def lambda_handler(event, context):
    records = event["Records"]
    if not records:
        raise ValueError("a batch was handed over holding no record")
    QUEUES.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps(event))
    return {{"relayed": [record["messageId"] for record in records]}}
"#
    )
}

/// Lambda, IAM and Amazon SQS on ONE engine — the shape `core/router` assembles — with the poll
/// passes of its mappings left to the MAPPINGS, which is what this suite is about: no poll
/// claim is taken here, so each mapping is polled by the poller its own create armed.
pub(crate) fn undriven_emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        std::sync::Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    router
}

/// The execution role of such a relay, wired BY HAND: the three reads its poller makes on the
/// source, the one send its handler makes to the sink, and the managed execution-role policy a
/// client attaches beside them.
async fn given_relay_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    source_arn: &str,
    sink_arn: &str,
) -> String {
    let role_arn = given_role(
        router,
        case,
        name,
        Some(json!([
            logs_only(),
            allow("sqs", &QUEUE_READS, source_arn),
            allow("sqs", &["SendMessage"], sink_arn),
        ])),
    )
    .await;
    let (status, attached) = iam(
        router,
        "AttachRolePolicy",
        &[("RoleName", name), ("PolicyArn", BASIC_EXECUTION_POLICY)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected AttachRolePolicy on {name:?} to answer 200, got {status}: \
         {attached}"
    );
    role_arn
}

/// Create the relay running as `role_arn`, pointed at the sink queue `sink_url` addresses, and
/// wait until it reports `Active`.
///
/// It states no `Timeout` and no `MemorySize`, so it runs in the DEFAULTS a create takes, which
/// is the configuration a client that asks for neither gets.
async fn create_relay(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    sink_url: &str,
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Environment": { "Variables": { SINK_VARIABLE: sink_url } },
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&relay_handler())),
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

/// Everything the queue `url` addresses hands over right now, DELETING each message so a later
/// look finds only what arrived after it: the body of each.
async fn take_everything(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let (status, answered) = call_sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ReceiveMessage to answer 200, got {status} {answered}"
    );
    let handed = answered["Messages"].as_array().cloned().unwrap_or_default();
    let mut bodies = Vec::with_capacity(handed.len());
    for message in &handed {
        let (status, deleted) = call_sqs(
            router,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DeleteMessage to answer 200, got {status} {deleted}"
        );
        bodies.push(
            message["Body"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a message with no Body: {message}"))
                .to_string(),
        );
    }
    bodies
}

/// Watch the sink until the mapping's own poller has relayed every body in `wanted`, and answer
/// each envelope that arrived.
///
/// The ONLY calls made while this waits are Amazon SQS's: nothing of Lambda's is called, and no
/// pass is driven from here, so what arrives is the work the mapping did by itself.
async fn relayed_envelopes(
    router: &MultiServiceRouter,
    case: &str,
    sink_url: &str,
    wanted: &BTreeSet<String>,
) -> Vec<Value> {
    let deadline = Instant::now() + WATCH_BUDGET;
    let mut relayed: Vec<Value> = Vec::new();
    loop {
        for body in take_everything(router, case, sink_url).await {
            relayed.push(serde_json::from_str(&body).unwrap_or_else(|error| {
                panic!("case {case:?}: the relayed envelope is not a document: {body} ({error})")
            }));
        }
        let carried = bodies_of(&relayed);
        if wanted.is_subset(&carried) {
            return relayed;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping must poll its source and hand its function what it \
             polled with nothing driving it, and of {wanted:?} only {carried:?} was relayed"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The `body` of every record the envelopes `relayed` carry.
fn bodies_of(relayed: &[Value]) -> BTreeSet<String> {
    records_of(relayed)
        .iter()
        .filter_map(|record| record["body"].as_str().map(str::to_string))
        .collect()
}

/// Every record the envelopes `relayed` carry, envelope by envelope.
fn records_of(relayed: &[Value]) -> Vec<Value> {
    relayed
        .iter()
        .flat_map(|envelope| envelope["Records"].as_array().cloned().unwrap_or_default())
        .collect()
}

/// Wait until the mapping `uuid` names reports `state`, which the CLOCK owes.
pub(crate) async fn await_state(
    router: &MultiServiceRouter,
    case: &str,
    uuid: &str,
    state: &str,
) {
    let deadline = Instant::now() + WATCH_BUDGET;
    loop {
        let read = get_mapping(router, uuid).await;
        if read.status == 200 && read.string("State").as_deref() == Some(state) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping {uuid} never reported {state}, last read {} {}",
            read.status,
            read.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Wait until the mapping `uuid` named is held no more, which is the removal the delete owed.
async fn await_removed(router: &MultiServiceRouter, case: &str, uuid: &str) {
    let deadline = Instant::now() + WATCH_BUDGET;
    loop {
        let read = get_mapping(router, uuid).await;
        if read.status == 404 {
            assert!(
                read.error_code().contains("ResourceNotFoundException"),
                "case {case:?}: a removed mapping must be the modelled not-found, got {}",
                read.text()
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping {uuid} was never removed, last read {} {}",
            read.status,
            read.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One row: what the mapping reads in, whether its create states `Enabled` at all, and how many
/// messages are sent while it is held and once it is gone.
struct Row {
    case: &'static str,
    slug: &'static str,
    batch_size: i64,
    /// Whether the create STATES `Enabled`; a row that does not relies on the member's
    /// documented default, which is what a client that leaves it out gets.
    states_enabled: bool,
    /// How many messages the row sends while the mapping is held, each of which must be
    /// relayed.
    before: usize,
    /// How many messages the row sends once the mapping is gone, each of which must stay put.
    after: usize,
}

/// The rows: one message per batch with `Enabled` stated against a batch ceiling above what is
/// waiting with `Enabled` left out, and one message either side of the delete against several.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one message per batch, Enabled stated, one message either side",
            slug: "own-poller-single",
            batch_size: 1,
            states_enabled: true,
            before: 1,
            after: 1,
        },
        Row {
            case: "a batch ceiling above what is waiting, Enabled left out, three sent either \
                   side",
            slug: "own-poller-default",
            batch_size: 10,
            states_enabled: false,
            before: 3,
            after: 3,
        },
    ]
}

/// RULE: a mapping reporting `Enabled` reads its source and invokes its function with no client
/// action at all, and from the delete onwards reads nothing — asserted with the passes left to
/// the mapping's own poller and with no call of this service made while the relay is waited
/// for.
#[tokio::test]
async fn a_mapping_polls_its_queue_with_nothing_driving_it() {
    for row in rows() {
        let case = row.case;
        let router = undriven_emulator();
        let (sink_url, sink_arn) =
            create_queue(&router, case, &format!("{}-sink", row.slug), &json!({})).await;
        // The queues are created with their DEFAULT attributes, as a client that states none
        // gets them.
        let (source_url, source_arn) =
            create_queue(&router, case, &format!("{}-source", row.slug), &json!({})).await;
        let role_arn = given_relay_role(
            &router,
            case,
            &format!("{}-role", row.slug),
            &source_arn,
            &sink_arn,
        )
        .await;
        let function = format!("{}-relay", row.slug);
        create_relay(&router, case, &function, &role_arn, &sink_url).await;

        let mut request = json!({
            "FunctionName": function,
            "EventSourceArn": source_arn,
            "BatchSize": row.batch_size,
        });
        if row.states_enabled {
            request["Enabled"] = json!(true);
        }
        let created = call(&router, "POST", MAPPINGS_URI, &request).await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: expected CreateEventSourceMapping to answer 202, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: the created mapping reports no UUID"));
        await_state(&router, case, &uuid, STATE_ENABLED).await;

        // The positive half: the messages are sent and the sink is watched, and the only calls
        // made in between are the queues' own — a mapping nothing re-armed and nothing drove
        // still consumes.
        let before: Vec<String> = (0..row.before)
            .map(|index| format!("before-{}-{index}", row.slug))
            .collect();
        for body in &before {
            send_message(&router, case, &source_url, body, None).await;
        }
        let sent: BTreeSet<String> = before.iter().cloned().collect();
        let envelopes = relayed_envelopes(&router, case, &sink_url, &sent).await;
        assert_eq!(
            bodies_of(&envelopes),
            sent,
            "case {case:?}: the records handed over must be exactly the messages that were sent"
        );
        for record in records_of(&envelopes) {
            assert_eq!(
                (
                    record["eventSource"].as_str(),
                    record["eventSourceARN"].as_str(),
                ),
                (Some(EVENT_SOURCE), Some(source_arn.as_str())),
                "case {case:?}: a record must say which source it came from, got {record}"
            );
        }
        for envelope in &envelopes {
            let held = envelope["Records"].as_array().map_or(0, Vec::len);
            assert!(
                held >= 1 && held <= usize::try_from(row.batch_size).unwrap_or(usize::MAX),
                "case {case:?}: one batch holds between one record and the mapping's BatchSize \
                 of {}, and this one holds {held}",
                row.batch_size
            );
        }

        // What the invocations processed was deleted from the source, so every message sent
        // before the delete is gone from the queue it came from.
        let deadline = Instant::now() + WATCH_BUDGET;
        loop {
            let counts = queue_message_counts(&router, case, &source_url).await;
            if counts == (0, 0, 0) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: a message an invocation processed is deleted, so the source must \
                 come to be drained, and it reports {counts:?} as (visible, in flight, delayed)"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }

        // The delete, and the removal it owes.
        let deleted = call(
            &router,
            "DELETE",
            &format!("{MAPPINGS_URI}/{uuid}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            (deleted.status, deleted.string("State").as_deref()),
            (202, Some(EVENT_SOURCE_MAPPING_STATE_DELETING)),
            "case {case:?}: the delete must answer the mapping as being deleted, got {} {}",
            deleted.status,
            deleted.text()
        );
        await_removed(&router, case, &uuid).await;

        // The negative half: every message sent now stays where it was sent, over a window of
        // many of the poller's own intervals — a mapping that was still polling would consume
        // inside them.
        let after: Vec<String> = (0..row.after)
            .map(|index| format!("after-{}-{index}", row.slug))
            .collect();
        for body in &after {
            send_message(&router, case, &source_url, body, None).await;
        }
        let waiting = u32::try_from(after.len()).unwrap_or(u32::MAX);
        for look in 0..QUIET_LOOKS {
            tokio::time::sleep(POLL_INTERVAL).await;
            let counts = queue_message_counts(&router, case, &source_url).await;
            assert_eq!(
                counts,
                (waiting, 0, 0),
                "case {case:?}: nothing polls a mapping this account no longer holds, so look \
                 {look} must find every message visible on the source, got {counts:?} as \
                 (visible, in flight, delayed)"
            );
            let sink = queue_message_counts(&router, case, &sink_url).await;
            assert_eq!(
                sink,
                (0, 0, 0),
                "case {case:?}: the function must not be invoked after the mapping is gone, and \
                 look {look} found the sink reporting {sink:?} as (visible, in flight, delayed)"
            );
        }

        // And what stayed is receivable by an ordinary consumer, body for body.
        let held: BTreeSet<String> = take_everything(&router, case, &source_url)
            .await
            .into_iter()
            .collect();
        assert_eq!(
            held,
            after.iter().cloned().collect::<BTreeSet<String>>(),
            "case {case:?}: every message sent after the delete must still be receivable, got \
             {held:?}"
        );
    }
}

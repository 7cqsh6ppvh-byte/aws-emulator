// SPDX-License-Identifier: CC0-1.0

//! The whole queue-policy differential over an event source mapping, driven by the mapping's
//! OWN poller: the background loop the create arms, rather than passes a suite makes itself.
//!
//! RULE: an `Enabled` mapping over an Amazon SQS queue reads that queue on its own — "Lambda
//! reads items from the event source and invokes the function" — and every one of those passes
//! is subject to the document the queue carries AT THAT INSTANT, so an explicit `Deny` of the
//! receive consuming the queue takes withholds the pass while the queue states it about its
//! READERS (every principal, or the whole account consuming it): nothing is handed over,
//! invoked or deleted, the message stays the queue's own and the mapping keeps reporting the
//! state it was in, while a `Deny` aimed at the function's execution role alone withholds none
//! of those reads — the poller's reads are not among the calls that role itself signs — and a
//! message withheld is delivered once the document stops withholding it.
//!
//! WHO such a statement has to name, and WHAT it may deny, is tabled by
//! `tests/all/event_source_queue_policy_reader_scope.rs` and
//! `tests/all/event_source_poll_resource_policy.rs`, which make their poll passes THEMSELVES
//! ([`crate::event_source_mappings::DrivenPolling`]) so that each assertion reads exactly what
//! one pass did. What is reached only here is the other half of that: the same sequence with no
//! client action driving it at all, so what every leg below observes is the work of the poll
//! loop a client's `CreateEventSourceMapping` left running. A mapping that reports `Enabled`
//! while nothing polls it would pass those suites and fail this one.
//!
//! The legs differ along what the rule generalises over, in the order a client drives them: a
//! calibration message with no document in force, one sent while the queue denies the receive
//! to every principal, one sent while it denies the receive to the execution role alone, and
//! the withheld message released by removing the attribute. The refusal the SAME document
//! answers this suite's own `ReceiveMessage` with is read beside it, because a resource-based
//! policy decides every principal's call on the resource.
//!
//! Nothing waits a span of its own choosing: every leg looks again until its condition holds
//! ([`CONVERGED`] is only the backstop against a chain that never gets there), and the withhold
//! is read over a window of the poller's own passes ([`WITHHELD_LOOKS`]), so no assertion
//! depends on how fast the host runs.
//!
//! The suite RUNS handlers, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::POLL_INTERVAL;
use smithy_server_runtime::MultiServiceRouter;

use crate::dynamodb_stream_event_source_delivery::KEY;
use crate::event_source_mapping_role_access::{allow, given_role, logs_only, QUEUE_READS};
use crate::event_source_mappings::{
    call_sqs, create_queue, get_mapping, given_enabled_mapping, messages_held, queue_message_counts,
    router_on, send_message,
};
use crate::event_source_poll_resource_policy::set_queue_policy;
use crate::python_runtime_bundled_sdk::given_table_arn;
use crate::sqs_event_source_revoked_downstream_grant::{given_function, held_item, SOURCE_ATTRIBUTE};

/// The `State` a mapping polls its event source in
/// (`EventSourceMappingConfiguration$State`).
const STATE_ENABLED: &str = "Enabled";

/// How long a leg looks for the state the clock owes it — a pass of the poll loop, the
/// invocation it hands its batch to, and the item that invocation writes downstream — before it
/// is a failure. PATIENCE, not a weakened expectation: every assertion below is unchanged.
const CONVERGED: Duration = Duration::from_secs(60);

/// How long between two looks while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How many of the poll loop's own passes the withhold is read over: a message the document
/// withholds has this many wake-ups of the mapping's poller to be delivered in, so the absence
/// is a withholding rather than one look that was early.
const WITHHELD_LOOKS: u32 = 10;

/// The action every statement below denies, as the queue's service names it.
const RECEIVE_ACTION: &str = "sqs:ReceiveMessage";

/// The error shape an authorization refusal of Amazon SQS names, and the status it carries.
const ACCESS_DENIED_SHAPE: &str = "AccessDeniedException";
/// See [`ACCESS_DENIED_SHAPE`].
const ACCESS_DENIED_STATUS: u16 = 403;

/// Lambda, Amazon SQS, Amazon DynamoDB, IAM and the token service over ONE engine, with the
/// poll passes of this engine's mappings left where production puts them: the loop the calls
/// that make a mapping arm.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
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
    router
}

/// The document one leg puts in force: one `Deny` of the receive, naming `principal`, on the
/// queue `queue_arn` names.
fn denying(principal: Value, queue_arn: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Deny",
            "Principal": principal,
            "Action": RECEIVE_ACTION,
            "Resource": queue_arn,
        }],
    })
}

/// Look until the item the handler writes for `body` is in `table`, and answer it — or
/// [`Value::Null`] when the chain never got there.
async fn delivered_item(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    body: &str,
) -> Value {
    let deadline = Instant::now() + CONVERGED;
    loop {
        let held = held_item(router, case, table, body).await;
        if held != Value::Null {
            return held;
        }
        if Instant::now() >= deadline {
            return Value::Null;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Look until the queue `url` addresses holds no message at all — neither waiting nor in flight
/// with a consumer — which is what a batch the mapping's loop polled and its function PROCESSED
/// leaves behind: the delete the pass makes follows the invocation it handed the batch to, so
/// this is the condition that says the pass is over and not only that the handler ran.
async fn drained(router: &MultiServiceRouter, case: &str, url: &str) -> u32 {
    let deadline = Instant::now() + CONVERGED;
    loop {
        let held = messages_held(queue_message_counts(router, case, url).await);
        if held == 0 || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE (above), driven end to end by the mapping's own poll loop: the calibration delivery, the
/// silent withhold while the queue denies its readers the receive, the refusal that same
/// document answers this caller's own receive with, the delivery that runs on under a deny aimed
/// at the execution role alone, and the withheld message released by removing the attribute.
#[tokio::test]
async fn a_queue_policy_decides_each_pass_of_the_mappings_own_poll_loop() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let case = "a mapping polled by its own loop, fenced and released";
    let router = emulator();
    let (url, queue_arn) = create_queue(&router, case, "policy-pipeline-queue", &json!({})).await;
    let table = "policy-pipeline-items".to_string();
    let table_arn = given_table_arn(&router, case, &table).await;
    let role_arn = given_role(
        &router,
        case,
        "policy-pipeline-role",
        Some(json!([
            allow("sqs", &QUEUE_READS, &queue_arn),
            allow("dynamodb", &["PutItem"], &table_arn),
            logs_only(),
        ])),
    )
    .await;
    let function = "policy-pipeline-fn".to_string();
    given_function(&router, case, &function, &role_arn, &table).await;
    let uuid = given_enabled_mapping(
        &router,
        case,
        &json!({
            "FunctionName": function,
            "EventSourceArn": queue_arn,
            "BatchSize": 1,
            "Enabled": true,
        }),
    )
    .await;

    // The calibration: with no document in force the loop consumes what the queue was sent, so
    // the handler's own item is in the table, carrying the source the record came from.
    let calibration = "pipeline-calibration";
    send_message(&router, case, &url, calibration, None).await;
    let delivered = delivered_item(&router, case, &table, calibration).await;
    assert_eq!(
        delivered,
        json!({ KEY: { "S": calibration }, SOURCE_ATTRIBUTE: { "S": queue_arn.clone() } }),
        "case {case:?}: the mapping's own poller must hand the calibration record to the \
         function, whose handler writes it with the source it came from, got {delivered}"
    );

    // And the pass that delivered it deleted it: the message the invocation processed is gone
    // from the queue it came from, which is what leaves the counts below about one message.
    let left = drained(&router, case, &url).await;
    assert_eq!(
        left, 0,
        "case {case:?}: the message the invocation processed must be deleted from the queue, \
         which still holds {left}"
    );

    // Denied to every principal: the message sent next is withheld, pass after pass of that
    // same loop, and nothing of the withhold reaches a caller.
    let withheld = "pipeline-withheld";
    set_queue_policy(
        &router,
        case,
        &url,
        Some(denying(json!("*"), &queue_arn)),
    )
    .await;
    send_message(&router, case, &url, withheld, None).await;
    for look in 0..WITHHELD_LOOKS {
        let held = held_item(&router, case, &table, withheld).await;
        assert_eq!(
            held,
            Value::Null,
            "case {case:?}: the queue denies its readers the receive, so the poller's pass \
             {look} can hand nothing over and the table must hold nothing for {withheld:?}, got \
             {held}"
        );
        let counts = queue_message_counts(&router, case, &url).await;
        assert_eq!(
            counts,
            (1, 0, 0),
            "case {case:?}: a withheld read takes nothing out of the queue, so at pass {look} \
             the message must still be visible on it, got {counts:?} as (visible, in flight, \
             delayed)"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let reading = get_mapping(&router, &uuid).await;
    assert_eq!(
        reading.string("State").as_deref(),
        Some(STATE_ENABLED),
        "case {case:?}: nothing of the withhold reaches a caller watching the mapping, which \
         must still report {STATE_ENABLED}, got {}",
        reading.text()
    );

    // The SAME document decides this caller's own receive, because a resource-based policy
    // decides every principal's call on the resource.
    let (status, refused) = call_sqs(&router, "ReceiveMessage", &json!({ "QueueUrl": url })).await;
    let shape = refused["__type"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        (status, shape.contains(ACCESS_DENIED_SHAPE)),
        (ACCESS_DENIED_STATUS, true),
        "case {case:?}: the queue's own deny must refuse this caller's receive with \
         {ACCESS_DENIED_STATUS} {ACCESS_DENIED_SHAPE}, got {status} with {refused}"
    );
    let message = refused["Message"]
        .as_str()
        .or_else(|| refused["message"].as_str())
        .unwrap_or_default();
    assert!(
        message.ends_with(&format!(
            "is not authorized to perform: {} on resource: {queue_arn} with an explicit deny in \
             a resource-based policy",
            RECEIVE_ACTION.to_lowercase()
        )),
        "case {case:?}: that refusal names the action it performed, the queue it addressed and \
         the document the decision rested on, got {message:?}"
    );

    // Narrowed to the execution role alone: that statement is about the calls the role itself
    // signs, so the loop's next pass hands the SAME message over.
    set_queue_policy(
        &router,
        case,
        &url,
        Some(denying(json!({ "AWS": role_arn.clone() }), &queue_arn)),
    )
    .await;
    let released = delivered_item(&router, case, &table, withheld).await;
    assert_ne!(
        released,
        Value::Null,
        "case {case:?}: a deny aimed at the execution role alone withholds no read of the \
         poller's, so the withheld message must be delivered, and the table holds nothing for it"
    );

    // And the attribute removed outright decides the same way for the message sent after it.
    let after = "pipeline-after-removal";
    let (status, cleared) = call_sqs(
        &router,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": "" } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: clearing the queue's policy must answer 200, got {status} {cleared}"
    );
    send_message(&router, case, &url, after, None).await;
    let last = delivered_item(&router, case, &table, after).await;
    assert_ne!(
        last,
        Value::Null,
        "case {case:?}: with the attribute gone the mapping's loop must deliver {after:?}, and \
         the table holds nothing for it"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! What `ReceiveMessage` hands over when the queue HOLDS something it may deliver, driven
//! over the wire (`POST /` with `X-Amz-Target: AmazonSQS.<Operation>`) through the shared
//! harness in [`super::support`].
//!
//! The rule under test: a receive answers with the messages the queue holds that are
//! available for delivery at the instant of the call — at most `MaxNumberOfMessages` of
//! them — and each comes over as the message that was enqueued: the `MessageId` the send
//! minted, that body, the MD5 digest of that body, a receipt handle minted for THIS
//! delivery, and an `ApproximateReceiveCount` counting the deliveries the message has had.
//! Nothing about a message's history withholds it: whether it has never been handed over,
//! whether its delay timer has only just been reached, or whether an earlier delivery's
//! visibility window has ended (by lapsing, by being asked for as the shortest window there
//! is, or by a visibility change), what the queue may deliver it hands over. The other side
//! of the same rule is that a message the clock still withholds — one in flight inside its
//! window, one whose delay has not been reached — is an empty success, so the selection is
//! availability and not "whatever the queue holds".
//!
//! The rows span what the rule generalises over: the queue TYPE (standard and FIFO, so the
//! rule is about availability and not about one queue type), HOW the message came to be
//! available (never delivered, a delay reached, and the three ways a delivery's window
//! ends), HOW MANY messages are available together, and the BOUND the receive asks for.
//!
//! A delay and a visibility window are documented durations measured in seconds at the
//! shortest, so no row sleeps for one: a row that needs one reached moves the instants a
//! stored message waits on into the past through the engine seam
//! [`super::support::emulator_over_engine`] hands back, and everything it then asserts goes
//! over the wire like any other request.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use md5::{Digest, Md5};
use serde_json::{json, Value};
use service_com_amazonaws_sqs_amazonsqs::state::{
    queue_name_from_url, ComAmazonawsSqsAmazonsqsState,
};
use smithy_server_runtime::MultiServiceRouter;

use super::support::{
    call, create_ok, emulator_over_engine, fifo_attributes, message_counts, messages, ok, REGION,
};

/// The span a delivery hides its message for, inside the documented range of
/// `ReceiveMessageRequest$VisibilityTimeout` ("Values range: 0 to 43200").
const HELD_UNDER: i64 = 600;

/// The documented minimum of that same range: a delivery that holds the message for no
/// time at all, so it is available again as the receive answers.
const NO_HOLD: i64 = 0;

/// The queue-level delay a row about a delay timer sends under: the documented maximum of
/// `CreateQueueRequest$Attributes`' `DelaySeconds` ("An integer from 0 to 900 (15
/// minutes)").
const DELAYED_BY: &str = "900";

/// The long poll a row that expects a delivery makes, inside the documented range of
/// `ReceiveMessageRequest$WaitTimeSeconds` ("The duration ... Valid values: an integer from
/// 0 to 20"), so a receive never races the send it follows.
const WAIT_SECONDS: i64 = 1;

/// The short poll a row that expects NOTHING makes: the same member's documented minimum,
/// which is the default. A row asserting that a withheld message is not handed over has
/// nothing to wait for.
const NO_WAIT: i64 = 0;

/// The digest a message must come over under, derived from the member's own rule — "an MD5
/// digest of the message body" — rather than from the emulator's own helper.
fn md5_of(body: &str) -> String {
    hex::encode(Md5::digest(body.as_bytes()))
}

/// What made the message available for the receive under test.
#[derive(Debug, Clone, Copy)]
enum Available {
    /// Sent and never handed over: the queue holds it and nothing hides it.
    Resident,
    /// Sent under the queue's delay, with that timer reached: a wait the clock has run out.
    DelayTimerReached,
    /// Handed over once under a window of its own, which the clock then ran out.
    WindowLapsed,
    /// Handed over once under the shortest window there is, so that delivery released it
    /// as it answered.
    ReleasedByAZeroLengthWindow,
    /// Handed over once, then released by a visibility change asking for no hold at all.
    ReleasedByAVisibilityChange,
}

impl Available {
    /// How many times the message had been handed over BEFORE the receive under test, which
    /// is what the count that receive reports counts up from.
    fn prior_deliveries(self) -> u32 {
        match self {
            Available::Resident | Available::DelayTimerReached => 0,
            Available::WindowLapsed
            | Available::ReleasedByAZeroLengthWindow
            | Available::ReleasedByAVisibilityChange => 1,
        }
    }

    /// Whether the row's queue holds its messages back with a delay first.
    fn delayed(self) -> bool {
        matches!(self, Available::DelayTimerReached)
    }
}

/// Why a message is NOT available to the receive under test.
#[derive(Debug, Clone, Copy)]
enum Withheld {
    /// Handed over under a window that is still running.
    InFlightInsideItsWindow,
    /// Sent under the queue's delay, with that timer not yet reached.
    DelayNotReached,
}

/// Make every instant the messages of the queue at `url` are WAITING on due, by moving it
/// into the past: a delay timer reached and a visibility window ended, without sleeping for
/// either. Nothing receives anything here, so the handles the queue holds are untouched.
fn reach_every_owed_instant(engine: &engine::InMemoryEngine, url: &str, case: &str) {
    let name = queue_name_from_url(url)
        .unwrap_or_else(|| panic!("case {case}: the url {url} names no queue"))
        .to_string();
    let past = SystemTime::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(SystemTime::now);
    let store = engine.state::<ComAmazonawsSqsAmazonsqsState>();
    let mut store = store.lock();
    let queue = store
        .queue_mut(REGION, &name)
        .unwrap_or_else(|| panic!("case {case}: no queue named {name}"));
    for message in &mut queue.messages {
        message.available_at = past;
        if message.invisible_until.is_some() {
            message.invisible_until = Some(past);
        }
    }
}

/// The attributes a row's queue is created with: the one attribute that makes a queue a
/// FIFO queue when the row drives one, plus the queue-level delay when the row is about a
/// delay timer.
fn queue_attributes(fifo: bool, delayed: bool) -> Value {
    let mut attributes = if fifo { fifo_attributes(&[]) } else { json!({}) };
    if delayed {
        attributes["DelaySeconds"] = json!(DELAYED_BY);
    }
    attributes
}

/// The name a row's queue takes, with the suffix a FIFO queue's name always carries.
fn queue_name(stem: &str, index: usize, fifo: bool) -> String {
    format!("{stem}-{index}{}", if fifo { ".fifo" } else { "" })
}

/// Send `body` to the queue at `url` and answer the `MessageId` the send minted. A FIFO
/// send carries the group it is ordered within and its own deduplication token, both of
/// which take "alphanumeric characters and punctuation" only, so `token` supplies them.
async fn send(router: &MultiServiceRouter, url: &str, body: &str, fifo: bool, token: &str) -> String {
    let mut request = json!({"QueueUrl": url, "MessageBody": body});
    if fifo {
        request["MessageGroupId"] = json!(format!("group-{token}"));
        request["MessageDeduplicationId"] = json!(format!("token-{token}"));
    }
    let sent = ok(router, "SendMessage", request).await;
    sent["MessageId"]
        .as_str()
        .unwrap_or_else(|| panic!("case sending {body:?}: a send mints a MessageId, got {sent}"))
        .to_string()
}

/// Receive at most `max` messages from the queue at `url` under `visibility_timeout`,
/// waiting `wait` seconds for them, and answer the messages that came over.
async fn receive(
    router: &MultiServiceRouter,
    url: &str,
    max: i64,
    visibility_timeout: i64,
    wait: i64,
) -> Vec<Value> {
    let reply = ok(
        router,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": max,
            "VisibilityTimeout": visibility_timeout,
            "WaitTimeSeconds": wait,
            "MessageSystemAttributeNames": ["All"],
        }),
    )
    .await;
    messages(&reply)
}

/// Receive the ONE message a row's queue holds, under `visibility_timeout`.
async fn receive_one(
    router: &MultiServiceRouter,
    url: &str,
    case: &str,
    visibility_timeout: i64,
) -> Value {
    let delivered = receive(router, url, 1, visibility_timeout, WAIT_SECONDS).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case}: expected the one message the queue holds, got {delivered:?}"
    );
    delivered.into_iter().next().unwrap_or(Value::Null)
}

/// The receipt handle a delivered message came over under.
fn handle_of(delivered: &Value, case: &str) -> String {
    delivered["ReceiptHandle"]
        .as_str()
        .filter(|handle| !handle.is_empty())
        .unwrap_or_else(|| panic!("case {case}: a delivery mints a ReceiptHandle, got {delivered}"))
        .to_string()
}

/// A message that is available for delivery is handed over, whatever made it available:
/// with the id, body and digest it was enqueued under, a handle minted for this delivery,
/// and a delivery count that counts it.
#[tokio::test]
async fn a_message_available_for_delivery_is_handed_over_whatever_made_it_available() {
    let states = [
        Available::Resident,
        Available::DelayTimerReached,
        Available::WindowLapsed,
        Available::ReleasedByAZeroLengthWindow,
        Available::ReleasedByAVisibilityChange,
    ];
    // (what the queue type is called in a case, whether it is a FIFO queue)
    let kinds = [("standard", false), ("fifo", true)];

    let mut index = 0;
    for (kind, fifo) in kinds {
        for state in states {
            index += 1;
            let case = format!("a {kind} queue whose message is available: {state:?}");
            let (router, engine) = emulator_over_engine();
            let url = create_ok(
                &router,
                &queue_name("available-message", index, fifo),
                &queue_attributes(fifo, state.delayed()),
            )
            .await;

            let body = format!("shipment {index} packed for {kind}");
            let message_id = send(&router, &url, &body, fifo, &index.to_string()).await;

            // Bring the queue into the state the row is about, and remember the handle an
            // earlier delivery minted so the row can tell this delivery's apart from it.
            let prior_handle = match state {
                Available::Resident => None,
                Available::DelayTimerReached => {
                    reach_every_owed_instant(&engine, &url, &case);
                    None
                }
                Available::WindowLapsed => {
                    let handle =
                        handle_of(&receive_one(&router, &url, &case, HELD_UNDER).await, &case);
                    reach_every_owed_instant(&engine, &url, &case);
                    Some(handle)
                }
                Available::ReleasedByAZeroLengthWindow => {
                    Some(handle_of(&receive_one(&router, &url, &case, NO_HOLD).await, &case))
                }
                Available::ReleasedByAVisibilityChange => {
                    let handle =
                        handle_of(&receive_one(&router, &url, &case, HELD_UNDER).await, &case);
                    let _ = ok(
                        &router,
                        "ChangeMessageVisibility",
                        json!({
                            "QueueUrl": url,
                            "ReceiptHandle": handle,
                            "VisibilityTimeout": NO_HOLD,
                        }),
                    )
                    .await;
                    Some(handle)
                }
            };

            let delivered = receive_one(&router, &url, &case, HELD_UNDER).await;
            assert_eq!(
                delivered["MessageId"].as_str(),
                Some(message_id.as_str()),
                "case {case}: expected the MessageId the send minted ({message_id}), got {delivered}"
            );
            assert_eq!(
                delivered["Body"].as_str(),
                Some(body.as_str()),
                "case {case}: expected the body {body:?} back, got {delivered}"
            );
            let digest = md5_of(&body);
            assert_eq!(
                delivered["MD5OfBody"].as_str(),
                Some(digest.as_str()),
                "case {case}: expected MD5OfBody {digest}, got {delivered}"
            );
            let deliveries = (state.prior_deliveries() + 1).to_string();
            assert_eq!(
                delivered["Attributes"]["ApproximateReceiveCount"].as_str(),
                Some(deliveries.as_str()),
                "case {case}: expected ApproximateReceiveCount {deliveries}, got {delivered}"
            );

            // The handle is this delivery's own, and it is the one that acts on the
            // message: the delete it drives takes the message out of the queue, read back
            // through the queue's own counters.
            let handle = handle_of(&delivered, &case);
            if let Some(prior) = &prior_handle {
                assert_ne!(
                    &handle, prior,
                    "case {case}: every delivery mints its own handle, got {handle} twice"
                );
            }
            let (status, answer) = call(
                &router,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case}: expected the delivery's handle to delete the message, got \
                 {status} with {answer}"
            );
            let counts = message_counts(&router, &url).await;
            assert_eq!(
                counts,
                (0, 0, 0),
                "case {case}: expected the queue to be empty after the delete, got {counts:?} \
                 (available, delayed, in flight)"
            );
        }
    }
}

/// Every message that is available together comes over in ONE receive, up to the bound the
/// request asks for, and each is projected from what was enqueued.
#[tokio::test]
async fn every_available_message_comes_over_in_one_receive_up_to_the_requested_bound() {
    // (how many messages the queue holds, the MaxNumberOfMessages the receive asks for,
    //  how many must come over)
    let rows = [(1usize, 10i64, 1usize), (3, 10, 3), (3, 2, 2)];
    // (what the queue type is called in a case, whether it is a FIFO queue)
    let kinds = [("standard", false), ("fifo", true)];

    let mut index = 0;
    for (kind, fifo) in kinds {
        for (held, max, expected) in rows {
            index += 1;
            let case =
                format!("a {kind} queue holding {held} message(s), a receive asking for {max}");
            let (router, _engine) = emulator_over_engine();
            let url = create_ok(
                &router,
                &queue_name("available-messages", index, fifo),
                &queue_attributes(fifo, false),
            )
            .await;

            // Each message is ordered within a group of its own, so on a FIFO queue every
            // one of them is deliverable at the same instant — order holds within a group,
            // and these rows are about how many come over, not about order.
            let mut ids: BTreeMap<String, String> = BTreeMap::new();
            for position in 0..held {
                let body = format!("payload {index}-{position}");
                let message_id = send(
                    &router,
                    &url,
                    &body,
                    fifo,
                    &format!("{index}-{position}"),
                )
                .await;
                ids.insert(body, message_id);
            }

            let delivered = receive(&router, &url, max, HELD_UNDER, WAIT_SECONDS).await;
            assert_eq!(
                delivered.len(),
                expected,
                "case {case}: expected {expected} message(s) over, got {delivered:?}"
            );
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut handles: BTreeSet<String> = BTreeSet::new();
            for message in &delivered {
                let body = message["Body"].as_str().unwrap_or_default().to_string();
                let expected_id = ids.get(&body).unwrap_or_else(|| {
                    panic!("case {case}: {body:?} was never sent, got {message}")
                });
                assert_eq!(
                    message["MessageId"].as_str(),
                    Some(expected_id.as_str()),
                    "case {case}: expected the MessageId the send minted ({expected_id}), got \
                     {message}"
                );
                let digest = md5_of(&body);
                assert_eq!(
                    message["MD5OfBody"].as_str(),
                    Some(digest.as_str()),
                    "case {case}: expected MD5OfBody {digest} for {body:?}, got {message}"
                );
                assert_eq!(
                    message["Attributes"]["ApproximateReceiveCount"].as_str(),
                    Some("1"),
                    "case {case}: a first delivery of {body:?} is counted once, got {message}"
                );
                let handle = handle_of(message, &case);
                assert!(
                    seen.insert(body.clone()),
                    "case {case}: {body:?} came over twice in one receive, got {delivered:?}"
                );
                assert!(
                    handles.insert(handle.clone()),
                    "case {case}: two messages came over under the same handle {handle}"
                );
            }

            // What came over is in flight; what the bound left behind is still available to
            // the next receive rather than lost.
            let counts = message_counts(&router, &url).await;
            let left = i64::try_from(held - expected).unwrap_or_default();
            let taken = i64::try_from(expected).unwrap_or_default();
            assert_eq!(
                counts,
                (left, 0, taken),
                "case {case}: expected {left} available and {taken} in flight, got {counts:?} \
                 (available, delayed, in flight)"
            );
        }
    }
}

/// A message the clock still withholds is an empty success, and the queue keeps it: the
/// selection a receive makes is what is AVAILABLE, not everything the queue holds.
#[tokio::test]
async fn a_message_the_clock_still_withholds_is_not_handed_over() {
    let states = [
        Withheld::InFlightInsideItsWindow,
        Withheld::DelayNotReached,
    ];
    // (what the queue type is called in a case, whether it is a FIFO queue)
    let kinds = [("standard", false), ("fifo", true)];

    let mut index = 0;
    for (kind, fifo) in kinds {
        for state in states {
            index += 1;
            let case = format!("a {kind} queue whose message is withheld: {state:?}");
            let delayed = matches!(state, Withheld::DelayNotReached);
            let (router, _engine) = emulator_over_engine();
            let url = create_ok(
                &router,
                &queue_name("withheld-message", index, fifo),
                &queue_attributes(fifo, delayed),
            )
            .await;
            let body = format!("withheld {index}");
            let _ = send(&router, &url, &body, fifo, &index.to_string()).await;

            if matches!(state, Withheld::InFlightInsideItsWindow) {
                let _ = receive_one(&router, &url, &case, HELD_UNDER).await;
            }

            let delivered = receive(&router, &url, 10, HELD_UNDER, NO_WAIT).await;
            assert!(
                delivered.is_empty(),
                "case {case}: expected no message over, got {delivered:?}"
            );
            // The message is still there — withheld for now, not lost.
            let counts = message_counts(&router, &url).await;
            let expected = if delayed { (0, 1, 0) } else { (0, 0, 1) };
            assert_eq!(
                counts,
                expected,
                "case {case}: expected the queue to still hold the message as {expected:?}, got \
                 {counts:?} (available, delayed, in flight)"
            );
        }
    }
}

// SPDX-License-Identifier: CC0-1.0

//! What a FIFO queue's receipt handle still acts on once the message it was minted for has
//! been RELEASED back to the queue, driven over the wire (`POST /` with
//! `X-Amz-Target: AmazonSQS.<Operation>`) through the shared harness in [`super::support`].
//!
//! The rule under test: on a FIFO queue the lease a receive hands over ends with the
//! visibility window it was handed under — "processed one at a time, in strict order", so a
//! message released back to its group is the next consumer's — and the handle that receive
//! minted then acts on nothing: every operation taking a `ReceiptHandle` refuses it as the
//! parameter VALUE it is, `InvalidParameterValue` at HTTP 400 reading "Value {handle} for
//! parameter ReceiptHandle is invalid. Reason: The receipt handle has expired.", with the
//! legacy query report every error of this `awsQueryCompatible` service carries, and leaves
//! the message where it is. A standard queue's handle keeps naming its message for as long
//! as the queue holds it ([`super::receipt_handle_lifetime`]), so the same release leaves
//! the call served there.
//!
//! The rows span what the rule generalises over: the queue TYPE (FIFO and standard, so the
//! refusal is the FIFO rule and not a rule about releases), HOW the window ended (a window
//! the clock lapsed, and a zero-length one the receive asked for), and the OPERATION the
//! handle is presented to — both single-message calls and both batch forms, where the
//! outcome is that ENTRY's.
//!
//! A visibility window is a documented duration measured in seconds at the shortest, so no
//! row sleeps for one: a row that lets a window lapse moves the instant the message stays
//! hidden until into the past through the engine seam
//! [`super::support::emulator_over_engine`] hands back, and everything it then asserts goes
//! over the wire like any other request.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sqs_amazonsqs::state::{
    queue_name_from_url, ComAmazonawsSqsAmazonsqsState,
};
use smithy_server_runtime::MultiServiceRouter;

use super::support::{
    call, call_with_headers, create_ok, emulator_over_engine, error_code, fifo_attributes,
    message_counts, messages, ok, QUERY_ERROR_HEADER, REGION,
};

/// The error code a refusal of a `ReceiptHandle` value carries, and the status it comes
/// with: the two names this `awsQueryCompatible` service reports that class under are the
/// code below and the shape id the body names it by.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
const REFUSED_STATUS: u16 = 400;

/// The legacy query report that refusal travels under, beside the fault side a refusal the
/// caller caused is reported with.
const INVALID_PARAMETER_VALUE_REPORT: &str = "InvalidParameterValue;Sender";

/// The visibility timeout a row receives under when it lets the CLOCK end the window.
/// Inside the documented range of `ReceiveMessageRequest$VisibilityTimeout` ("Values range:
/// 0 to 43200").
const HELD_UNDER: i64 = 600;

/// The span a row asks a visibility change for, inside the same documented range.
const CHANGED_TO: i64 = 60;

/// How AWS words the refusal of a handle whose lease has ended: fixed text with the handle
/// the request carried filled in.
fn expired_handle_message(receipt_handle: &str) -> String {
    format!(
        "Value {receipt_handle} for parameter ReceiptHandle is invalid. \
         Reason: The receipt handle has expired."
    )
}

/// How the window the handle was minted under came to an end.
#[derive(Debug, Clone, Copy)]
enum Released {
    /// The receive asked for a window of the documented minimum, so the message was
    /// released at once.
    ByAZeroLengthWindow,
    /// The receive asked for a window of its own and the CLOCK ran it out.
    ByTheWindowLapsing,
}

/// The operation a row presents the released handle to.
#[derive(Debug, Clone, Copy)]
enum Through {
    Delete,
    ChangeVisibility,
    DeleteBatch,
    ChangeVisibilityBatch,
}

impl Through {
    /// The operation's name on the wire.
    fn operation(self) -> &'static str {
        match self {
            Through::Delete => "DeleteMessage",
            Through::ChangeVisibility => "ChangeMessageVisibility",
            Through::DeleteBatch => "DeleteMessageBatch",
            Through::ChangeVisibilityBatch => "ChangeMessageVisibilityBatch",
        }
    }

    /// The request that presents `receipt_handle` to it against the queue at `url`.
    fn request(self, url: &str, receipt_handle: &str) -> Value {
        match self {
            Through::Delete => json!({"QueueUrl": url, "ReceiptHandle": receipt_handle}),
            Through::ChangeVisibility => json!({
                "QueueUrl": url,
                "ReceiptHandle": receipt_handle,
                "VisibilityTimeout": CHANGED_TO,
            }),
            Through::DeleteBatch => json!({
                "QueueUrl": url,
                "Entries": [{"Id": "only", "ReceiptHandle": receipt_handle}],
            }),
            Through::ChangeVisibilityBatch => json!({
                "QueueUrl": url,
                "Entries": [{
                    "Id": "only",
                    "ReceiptHandle": receipt_handle,
                    "VisibilityTimeout": CHANGED_TO,
                }],
            }),
        }
    }

    /// Whether this operation answers per ENTRY rather than through the call's own status.
    fn batched(self) -> bool {
        matches!(self, Through::DeleteBatch | Through::ChangeVisibilityBatch)
    }

    /// Whether a call this operation serves takes the message out of the queue.
    fn deletes(self) -> bool {
        matches!(self, Through::Delete | Through::DeleteBatch)
    }
}

/// Make the visibility window of every message the queue at `url` still hides lapse, by
/// moving the instant it stays hidden until into the past — the end of a window, reached
/// without sleeping for it. Nothing receives the message, so no later receive can be what
/// ends the lease.
fn lapse_window(engine: &engine::InMemoryEngine, url: &str) {
    let name = queue_name_from_url(url)
        .unwrap_or_else(|| panic!("case lapsing {url}: the url names no queue"))
        .to_string();
    let past = SystemTime::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(SystemTime::now);
    let store = engine.state::<ComAmazonawsSqsAmazonsqsState>();
    let mut store = store.lock();
    let queue = store
        .queue_mut(REGION, &name)
        .unwrap_or_else(|| panic!("case lapsing {url}: no queue named {name}"));
    for message in &mut queue.messages {
        if message.invisible_until.is_some() {
            message.invisible_until = Some(past);
        }
    }
}

/// Send one message to the queue at `url`, which carries a group and a deduplication token
/// on a FIFO queue and neither on a standard one.
async fn send_one(router: &MultiServiceRouter, url: &str, fifo: bool) {
    let mut body = json!({"QueueUrl": url, "MessageBody": "payload"});
    if fifo {
        body["MessageGroupId"] = json!("group");
        body["MessageDeduplicationId"] = json!("token");
    }
    let _ = ok(router, "SendMessage", body).await;
}

/// Receive the one message the queue at `url` holds under `visibility_timeout`, and answer
/// the handle that receive minted.
async fn receive_handle(
    router: &MultiServiceRouter,
    url: &str,
    case: &str,
    visibility_timeout: i64,
) -> String {
    let reply = ok(
        router,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 1,
            "VisibilityTimeout": visibility_timeout,
            // Inside the documented `WaitTimeSeconds` range ("an integer from 0 to 20"), so
            // a receive does not have to race the send it follows.
            "WaitTimeSeconds": 1,
        }),
    )
    .await;
    let delivered = messages(&reply);
    assert_eq!(
        delivered.len(),
        1,
        "case {case}: the receive must hand over the one message sent, got {reply}"
    );
    delivered[0]["ReceiptHandle"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a received message carries a handle, got {reply}"))
        .to_string()
}

/// `(the entry's Code, the entry's Message)` of the one `Failed` entry of a batch answer,
/// or `None` when the answer reports none.
fn failed_entry(answer: &Value) -> Option<(String, String)> {
    answer
        .get("Failed")
        .and_then(Value::as_array)
        .and_then(|entries| entries.first())
        .map(|entry| {
            (
                entry["Code"].as_str().unwrap_or_default().to_string(),
                entry["Message"].as_str().unwrap_or_default().to_string(),
            )
        })
}

/// The `Id`s a batch answer reports as served.
fn served(answer: &Value) -> Vec<String> {
    answer
        .get("Successful")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| entry["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A released FIFO handle is refused as an expired one by every operation that takes a
/// `ReceiptHandle`, and the message it named stays in the queue; the same release on a
/// standard queue leaves the call served.
#[tokio::test]
async fn a_released_fifo_handle_is_refused_as_expired_by_every_operation_that_takes_one() {
    let operations = [
        Through::Delete,
        Through::ChangeVisibility,
        Through::DeleteBatch,
        Through::ChangeVisibilityBatch,
    ];
    let releases = [Released::ByAZeroLengthWindow, Released::ByTheWindowLapsing];
    // (the queue type, whether the queue is a FIFO one)
    let kinds = [("fifo", true), ("standard", false)];

    let mut index = 0;
    for (kind, fifo) in kinds {
        for operation in operations {
            for release in releases {
                index += 1;
                let case = format!(
                    "a {kind} queue, {} after the window ended {release:?}",
                    operation.operation()
                );
                let (router, engine) = emulator_over_engine();
                let name = format!(
                    "released-handle-{index}{}",
                    if fifo { ".fifo" } else { "" }
                );
                let attributes = if fifo {
                    fifo_attributes(&[])
                } else {
                    json!({})
                };
                let url = create_ok(&router, &name, &attributes).await;
                send_one(&router, &url, fifo).await;

                // The handle under test, and the end of the window it was minted under.
                let under_test = match release {
                    Released::ByAZeroLengthWindow => {
                        receive_handle(&router, &url, &case, 0).await
                    }
                    Released::ByTheWindowLapsing => {
                        let handle = receive_handle(&router, &url, &case, HELD_UNDER).await;
                        lapse_window(&engine, &url);
                        handle
                    }
                };

                let (status, headers, answer) =
                    call_with_headers(&router, operation.operation(), &operation.request(&url, &under_test))
                        .await;
                if !fifo {
                    // The standard queue's handle still names its message, so the call is
                    // served and the operation does what it says.
                    assert_eq!(
                        (status, failed_entry(&answer)),
                        (200, None),
                        "case {case}: expected the call to be served, got {status} with {answer}"
                    );
                    let left = i64::from(!operation.deletes());
                    let counts = message_counts(&router, &url).await;
                    assert_eq!(
                        (counts.0 + counts.2, counts.1),
                        (left, 0),
                        "case {case}: expected {left} message(s) left, got {counts:?} \
                         (available, delayed, in flight)"
                    );
                    continue;
                }

                let expected = expired_handle_message(&under_test);
                if operation.batched() {
                    assert_eq!(
                        (status, served(&answer), failed_entry(&answer)),
                        (
                            200,
                            Vec::new(),
                            Some((INVALID_PARAMETER_VALUE.to_string(), expected.clone()))
                        ),
                        "case {case}: expected the entry to fail as an expired handle, got \
                         {status} with {answer}"
                    );
                } else {
                    assert_eq!(
                        (
                            status,
                            error_code(&answer),
                            answer
                                .get("message")
                                .or_else(|| answer.get("Message"))
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        ),
                        (
                            REFUSED_STATUS,
                            INVALID_PARAMETER_VALUE.to_string(),
                            expected.clone()
                        ),
                        "case {case}: expected a {REFUSED_STATUS} {INVALID_PARAMETER_VALUE} \
                         reading {expected:?}, got {status} with {answer}"
                    );
                    assert_eq!(
                        headers
                            .get(QUERY_ERROR_HEADER)
                            .and_then(|value| value.to_str().ok()),
                        Some(INVALID_PARAMETER_VALUE_REPORT),
                        "case {case}: expected {QUERY_ERROR_HEADER} \
                         {INVALID_PARAMETER_VALUE_REPORT:?}, got {answer}"
                    );
                }

                // Nothing happened to the message: it is still in the queue, available to
                // the next consumer of its group.
                let counts = message_counts(&router, &url).await;
                assert_eq!(
                    (counts.0, counts.1, counts.2),
                    (1, 0, 0),
                    "case {case}: a refused call must leave the message available, got \
                     {counts:?} (available, delayed, in flight)"
                );
            }
        }
    }
}

/// The released message is handed over again, under a NEW handle that does act on it: the
/// lease moved to the next receive rather than being lost, and the delivery is counted.
#[tokio::test]
async fn a_released_fifo_message_is_handed_over_again_under_a_handle_that_acts_on_it() {
    let (router, engine) = emulator_over_engine();
    let url = create_ok(&router, "released-handle-reissued.fifo", &fifo_attributes(&[])).await;
    send_one(&router, &url, true).await;

    let case = "the released handle";
    let released = receive_handle(&router, &url, case, HELD_UNDER).await;
    lapse_window(&engine, &url);

    let (status, answer) = call(
        &router,
        "DeleteMessage",
        &json!({"QueueUrl": url, "ReceiptHandle": released}),
    )
    .await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (REFUSED_STATUS, INVALID_PARAMETER_VALUE),
        "case {case}: expected the released handle to be refused, got {status} with {answer}"
    );

    // The next receive hands the same message over again, under a handle of its own, and
    // counts the delivery.
    let reply = ok(
        &router,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 1,
            "VisibilityTimeout": HELD_UNDER,
            "WaitTimeSeconds": 1,
            "MessageSystemAttributeNames": ["All"],
        }),
    )
    .await;
    let delivered = messages(&reply);
    assert_eq!(
        delivered.len(),
        1,
        "case a receive after the release: expected the message again, got {reply}"
    );
    let reissued = delivered[0]["ReceiptHandle"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_ne!(
        reissued, released,
        "case a receive after the release: every receive mints its own handle"
    );
    assert_eq!(
        delivered[0]["Attributes"]["ApproximateReceiveCount"].as_str(),
        Some("2"),
        "case a receive after the release: the second delivery must be counted, got {reply}"
    );

    // And that handle is the one that acts on the message: the delete it drives takes the
    // message out of the queue, read back through the queue's own counters.
    let (status, answer) = call(
        &router,
        "DeleteMessage",
        &json!({"QueueUrl": url, "ReceiptHandle": reissued}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the reissued handle: expected the delete to be served, got {status} with {answer}"
    );
    let counts = message_counts(&router, &url).await;
    assert_eq!(
        counts,
        (0, 0, 0),
        "case after the delete: the message must be gone, got {counts:?}"
    );
}

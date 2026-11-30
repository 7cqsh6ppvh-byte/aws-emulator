// SPDX-License-Identifier: CC0-1.0

//! What a LONG POLL answers when a message arrives while it is waiting.
//!
//! RULE: "The duration (in seconds) for which the call waits for a message to arrive in the
//! queue before returning. If a message is available, the call returns sooner than
//! WaitTimeSeconds" (`ReceiveMessageRequest$WaitTimeSeconds`) — so a receive that is waiting
//! when a sender puts a message on the queue is answered WITH that message, and never with the
//! empty success a wait that ran out answers.
//!
//! The cases differ along when the message becomes available relative to the wait: one sent
//! while the receive is in flight, and one already on the queue when the receive is made. Both
//! are answered the same way, which is the whole of the rule.
//!
//! What is asserted is WHAT the call answered and never how long it took: nothing here reads a
//! clock or waits out a span of its own, and the send and the receive are made CONCURRENTLY, so
//! a host of any speed sees the same answer.

use serde_json::json;

use super::support::{create_ok, emulator, messages, ok};

/// The span the receive is willing to wait: generous, because the assertion is about what the
/// call answers and not about how long it waits — a loaded host delays the answer instead of
/// changing it.
const WAIT_SECONDS: i64 = 20;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_is_answered_with_the_message_that_arrives_while_it_waits() {
    let router = emulator();
    let url = create_ok(&router, "long-poll-arrival", &json!({})).await;

    // Case "sent while the receive is in flight": the two calls are made together, so the send
    // lands while the receive is waiting (or just before it is made — either way the queue has
    // the message and the receive must hand it over).
    let body = "arrived-during-the-wait";
    let receiving = ok(
        &router,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": WAIT_SECONDS,
        }),
    );
    let sending = ok(
        &router,
        "SendMessage",
        json!({ "QueueUrl": url, "MessageBody": body }),
    );
    let (received, _sent) = tokio::join!(receiving, sending);
    let handed = messages(&received);
    assert_eq!(
        handed.len(),
        1,
        "case \"sent while the receive is in flight\": the long poll must be answered with the \
         message that arrived, got {received}"
    );
    assert_eq!(
        handed[0]["Body"].as_str(),
        Some(body),
        "case \"sent while the receive is in flight\": expected the body {body:?}, got \
         {received}"
    );

    // Case "already on the queue": the same call, made when the message is already waiting.
    let next = "waiting-before-the-receive";
    let _ = ok(
        &router,
        "SendMessage",
        json!({ "QueueUrl": url, "MessageBody": next }),
    )
    .await;
    let received = ok(
        &router,
        "ReceiveMessage",
        json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": WAIT_SECONDS,
        }),
    )
    .await;
    let handed = messages(&received);
    assert_eq!(
        handed.len(),
        1,
        "case \"already on the queue\": the long poll must be answered with the message the \
         queue held, got {received}"
    );
    assert_eq!(
        handed[0]["Body"].as_str(),
        Some(next),
        "case \"already on the queue\": expected the body {next:?}, got {received}"
    );
}

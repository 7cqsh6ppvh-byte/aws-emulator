// SPDX-License-Identifier: CC0-1.0

//! How a value supplied where a receipt handle was expected is MATCHED against the handles a
//! queue holds, driven over the wire through the shared harness in [`super::support`].
//!
//! The rule under test: **a receipt handle is matched by its LEADING content**, so a value
//! that begins with a handle the queue minted names that handle's message and whatever
//! follows it is ignored — even where the padding takes the value past the length a handle
//! itself has. A consumer whose handle was round-tripped through a store or a url that
//! appended characters still extends, releases and deletes its message. Characters placed
//! BEFORE a handle leave the value beginning with no handle at all, so it names nothing and
//! the call is refused `ReceiptHandleIsInvalid` with the sentence that QUOTES the value the
//! request carried — which is what tells a consumer holding many handles which one was
//! rejected.
//!
//! The tables span what the rule generalises over: where the padding sits (after the handle,
//! before it, both), how much of it there is (one character, up to the length a handle has,
//! past it), what it is made of, and the operation the handle is presented to (both
//! visibility changes and both deletes).

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::support::{
    call, create_ok, emulator, error_code, message_counts, messages, message_of, ok,
};

/// The longest value this service treats as a receipt handle on its own, from the `Policy`
/// attribute's neighbourhood of bounds: a handle a consumer holds is bounded, and the rule
/// under test is that padding PAST that bound is still matched by what the value begins
/// with. Source: the bound the service's own receipt-handle form carries.
const HANDLE_LENGTH_BOUND: usize = 1_024;

/// The span a row receives under, so the message it holds stays in flight for the whole
/// test. Inside the documented range of `ReceiveMessageRequest$VisibilityTimeout` ("Values
/// range: 0 to 43200").
const HELD_UNDER: i64 = 600;

/// The span a visibility change asks for, inside the same documented range.
const CHANGED_TO: i64 = 120;

/// Send one message to the queue at `url`.
async fn send(router: &MultiServiceRouter, url: &str, body: &str) {
    let _ = ok(
        router,
        "SendMessage",
        json!({"QueueUrl": url, "MessageBody": body}),
    )
    .await;
}

/// Receive one message from the queue at `url` and answer the receipt handle it was handed
/// under.
async fn receive_handle(router: &MultiServiceRouter, url: &str) -> String {
    let reply = ok(
        router,
        "ReceiveMessage",
        json!({"QueueUrl": url, "VisibilityTimeout": HELD_UNDER}),
    )
    .await;
    let received = messages(&reply);
    assert_eq!(
        received.len(),
        1,
        "case receiving from {url}: expected the one sent message, got {reply}"
    );
    received[0]["ReceiptHandle"]
        .as_str()
        .unwrap_or_else(|| panic!("case receiving from {url}: the message carries no handle"))
        .to_string()
}

/// The padding a row appends, as the value it makes of `handle`.
fn padded(handle: &str, pad: &str) -> String {
    format!("{handle}{pad}")
}

/// A value whose LEADING content is a handle the queue holds names that handle's message,
/// however much is appended after it — the visibility change applies, and the message is
/// still the one in flight.
#[tokio::test]
async fn a_handle_with_trailing_padding_acts_on_its_message() {
    // (case, the padding appended after the handle)
    let rows: Vec<(&str, String)> = vec![
        ("one character", "x".to_string()),
        ("a run of padding", "=".repeat(16)),
        (
            "padding of characters no handle holds",
            " and then some!".to_string(),
        ),
        (
            "padding that takes the value one character past the bound a handle has",
            "p".repeat(HANDLE_LENGTH_BOUND + 1),
        ),
        (
            "padding well past that bound",
            "p".repeat(HANDLE_LENGTH_BOUND * 2),
        ),
    ];

    for (index, (case, pad)) in rows.iter().enumerate() {
        let router = emulator();
        let url = create_ok(&router, &format!("padded-handle-{index}"), &json!({})).await;
        send(&router, &url, case).await;
        let handle = receive_handle(&router, &url).await;
        let value = padded(&handle, pad);
        assert!(
            value.len() > handle.len(),
            "case {case}: the row must pad the handle"
        );

        let (status, parsed) = call(
            &router,
            "ChangeMessageVisibility",
            &json!({
                "QueueUrl": &url,
                "ReceiptHandle": &value,
                "VisibilityTimeout": CHANGED_TO,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: a value beginning with the handle names its message, got {status} \
             with {parsed}"
        );
        // The message is still in flight: the change moved its window, it did not release
        // or remove it.
        assert_eq!(
            message_counts(&router, &url).await,
            (0, 0, 1),
            "case {case}: the message must still be the one in flight"
        );

        // The same value deletes it, which is the other operation that resolves a handle.
        let (status, parsed) = call(
            &router,
            "DeleteMessage",
            &json!({"QueueUrl": &url, "ReceiptHandle": &value}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: the same value deletes the message, got {status} with {parsed}"
        );
        assert_eq!(
            message_counts(&router, &url).await,
            (0, 0, 0),
            "case {case}: the delete must leave the queue empty"
        );
    }
}

/// One row of the leading-padding table: the case, and how the value the request carries is
/// made out of the handle the queue minted.
type PaddedRow = (&'static str, fn(&str) -> String);

/// A value that does not BEGIN with a handle the queue holds names nothing of it: where the
/// padding leaves the value short enough to be a handle it is refused as the `ReceiptHandle`
/// value that names no message, and where the padding takes it past the length a handle has
/// it can name no handle at all — `ReceiptHandleIsInvalid` at HTTP 404. A delete, which has
/// no message of its own to report on, answers the handle refusal either way. Every row's
/// padding is written in the alphabet a handle is encoded in, so each refusal QUOTES the
/// value the request carried, whatever its length (`super::visibility_change` pins the other
/// side: a value holding a character no such token does is answered the class alone).
/// The message is left exactly as it was.
#[tokio::test]
async fn a_handle_with_leading_padding_is_refused() {
    // (case, how the value is made of the handle)
    let rows: Vec<PaddedRow> = vec![
        ("one character before the handle", |handle| {
            format!("x{handle}")
        }),
        ("a run of padding before it", |handle| {
            format!("{}{handle}", "=".repeat(16))
        }),
        ("padding on both sides of it", |handle| {
            format!("x{handle}x")
        }),
        (
            "padding before it that takes the value past the bound a handle has",
            |handle| format!("{}{handle}", "p".repeat(HANDLE_LENGTH_BOUND)),
        ),
    ];

    for (index, (case, build)) in rows.iter().enumerate() {
        let router = emulator();
        let url = create_ok(&router, &format!("prefixed-handle-{index}"), &json!({})).await;
        send(&router, &url, case).await;
        let handle = receive_handle(&router, &url).await;
        let value = build(&handle);
        // Every row pads with characters the alphabet a handle is encoded in holds, so the
        // value is WRITTEN as a handle whatever its length and the refusal quotes it.
        let handle_refusal =
            format!("The input receipt handle {value:?} is not a valid receipt handle.");
        // Past the length a handle has the value can name no handle at all, so the visibility
        // change answers the handle refusal; inside it the value is a `ReceiptHandle` naming
        // no message of this queue, which is the parameter fault that call reports.
        let could_name_a_handle = value.len() <= HANDLE_LENGTH_BOUND;

        let (status, parsed) = call(
            &router,
            "ChangeMessageVisibility",
            &json!({
                "QueueUrl": &url,
                "ReceiptHandle": &value,
                "VisibilityTimeout": CHANGED_TO,
            }),
        )
        .await;
        let expected = match could_name_a_handle {
            false => (404, "ReceiptHandleIsInvalid", handle_refusal.clone()),
            true => (
                400,
                "InvalidParameterValue",
                format!(
                    "Value {value} for parameter ReceiptHandle is invalid. Reason: Message \
                     does not exist or is not available for visibility timeout change."
                ),
            ),
        };
        assert_eq!(
            (status, error_code(&parsed).as_str(), message_of(&parsed)),
            expected,
            "case ChangeMessageVisibility on {case}: expected {expected:?}, got {status} with \
             {parsed}"
        );

        let (status, parsed) = call(
            &router,
            "DeleteMessage",
            &json!({"QueueUrl": &url, "ReceiptHandle": &value}),
        )
        .await;
        assert_eq!(
            (status, error_code(&parsed).as_str(), message_of(&parsed)),
            (404, "ReceiptHandleIsInvalid", handle_refusal),
            "case DeleteMessage on {case}: expected the handle refusal, got {status} with \
             {parsed}"
        );

        // Nothing happened to the message: it is still the one in flight, and the handle it
        // was handed under still acts on it.
        assert_eq!(
            message_counts(&router, &url).await,
            (0, 0, 1),
            "case {case}: a refused call must leave the message as it was"
        );
        let (status, parsed) = call(
            &router,
            "DeleteMessage",
            &json!({"QueueUrl": &url, "ReceiptHandle": &handle}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: the handle itself still names the message, got {status} with {parsed}"
        );
    }
}

/// A BATCH entry is judged by the same reading: an entry whose value begins with the handle
/// is applied, and one that does not fails on its own entry with the quoted sentence.
#[tokio::test]
async fn a_batch_entry_is_matched_by_its_leading_content() {
    let router = emulator();
    let url = create_ok(&router, "padded-handle-batch", &json!({})).await;
    send(&router, &url, "first").await;
    send(&router, &url, "second").await;
    let first = receive_handle(&router, &url).await;
    let second = receive_handle(&router, &url).await;
    let suffixed = padded(&first, &"s".repeat(HANDLE_LENGTH_BOUND + 1));
    let prefixed = format!("lead{second}");

    let answer = ok(
        &router,
        "ChangeMessageVisibilityBatch",
        json!({"QueueUrl": &url, "Entries": [
            {"Id": "suffixed", "ReceiptHandle": &suffixed, "VisibilityTimeout": CHANGED_TO},
            {"Id": "prefixed", "ReceiptHandle": &prefixed, "VisibilityTimeout": CHANGED_TO},
        ]}),
    )
    .await;

    let succeeded: Vec<String> = answer["Successful"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| entry["Id"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        succeeded,
        vec!["suffixed".to_string()],
        "case a batch of both kinds: only the value beginning with a handle is applied, got \
         {answer}"
    );
    let failed: Vec<(String, String, String)> = answer["Failed"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                entry["Id"].as_str().unwrap_or_default().to_string(),
                entry["Code"].as_str().unwrap_or_default().to_string(),
                entry["Message"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        failed,
        vec![(
            "prefixed".to_string(),
            "ReceiptHandleIsInvalid".to_string(),
            format!("The input receipt handle {prefixed:?} is not a valid receipt handle."),
        )],
        "case a batch of both kinds: the prefixed entry must fail quoting its value, got \
         {answer}"
    );
    // Both messages are still in flight: the applied entry moved a window and the refused
    // one changed nothing.
    assert_eq!(
        message_counts(&router, &url).await,
        (0, 0, 2),
        "case a batch of both kinds: both messages must still be in flight"
    );
}

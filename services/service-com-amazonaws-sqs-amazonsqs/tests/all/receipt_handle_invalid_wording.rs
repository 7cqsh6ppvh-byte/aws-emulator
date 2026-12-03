// SPDX-License-Identifier: CC0-1.0

//! How a `ReceiptHandleIsInvalid` refusal names the value it rejected, driven over the wire
//! (`POST /` with `X-Amz-Target: AmazonSQS.<Operation>`) through the shared harness in
//! [`super::support`].
//!
//! The rule under test: a refusal of a value supplied where a receipt handle was expected
//! QUOTES that value when it is written as a receipt handle — a token of the alphabet a
//! handle is encoded in — reading `The input receipt handle "<value>" is not a valid receipt
//! handle.`, and states the class alone, `The input receipt handle is invalid.`, for a value
//! holding a character no such token does. The quoted value is the only discriminator a
//! consumer presenting several handles (a delete loop, a hand-rolled batch) has for WHICH of
//! them was refused; a value this service could not read as a token at all is never echoed
//! back.
//!
//! The rows span what the rule generalises over: the FORM of the value (a short token, a
//! single token character, a token of punctuation alone, a value carrying a hyphen, an
//! underscore or a space, and a token longer than any handle) and the OPERATION it is
//! presented to — both single-message calls, where the refusal is the whole call's, and both
//! batch forms, where it is that ENTRY's.
//!
//! The rows span what the rule generalises over: the FORM of the value (a short token, a
//! single token character, a token of punctuation alone, a value carrying a hyphen, an
//! underscore or a space, and a token longer than any handle) and the OPERATION it is
//! presented to — both single-message calls, where the refusal is the whole call's, and both
//! batch forms, where it is that ENTRY's.
//!
//! The sibling classes are not this suite's: a value that IS a receipt handle of another
//! queue, or of an incarnation that is gone, is refused for what it NAMES
//! ([`super::receipt_handle_provenance`]), and one naming a message this queue no longer
//! holds is a `ReceiptHandle` VALUE refusal ([`super::visibility_change`]).

use serde_json::{json, Value};

use super::support::{
    call_with_headers, create_ok, emulator, error_code, error_shape, message_counts, messages, ok,
    QUERY_ERROR_HEADER,
};

/// The class this refusal names, as the model declares it, and the status that class
/// carries (`smithy_query(query="operation", operation="DeleteMessage",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`
/// lists `ReceiptHandleIsInvalid` with `httpError` 404).
const SHAPE: &str = "com.amazonaws.sqs#ReceiptHandleIsInvalid";
const CODE: &str = "ReceiptHandleIsInvalid";
const STATUS: u16 = 404;

/// The legacy query report it travels under: the model's `awsQueryError.code` for that
/// shape, beside the fault side a refusal the caller caused is reported with.
const QUERY_REPORT: &str = "ReceiptHandleIsInvalid;Sender";

/// The sentence the refusal carries for a value that is not written as a receipt handle at
/// all: fixed text, naming nothing of the request.
const NOT_A_HANDLE: &str = "The input receipt handle is invalid.";

/// The sentence it carries for a value that IS written as one: the rejected handle, quoted.
fn unissued_handle(receipt_handle: &str) -> String {
    format!("The input receipt handle {receipt_handle:?} is not a valid receipt handle.")
}

/// The span a visibility change asks for, inside the documented range of
/// `ChangeMessageVisibilityRequest$VisibilityTimeout` ("Values range: 0 to 43200").
const CHANGED_TO: i64 = 30;

/// The value catalog: for each row, what the value is and whether it is written as one of
/// the opaque tokens a receipt handle is.
///
/// A token is written in the alphabet the handle encoding uses (`A-Z`, `a-z`, `0-9`, `+`,
/// `/` and `=`), so a value carrying a hyphen, an underscore or a space is none. Its LENGTH
/// decides nothing here: RECORDED — a token padded past the length a handle has is quoted
/// back all the same, so what the length decides is which values can NAME a handle a queue
/// holds (`super::receipt_handle_leading_content`).
fn value_cases() -> Vec<(&'static str, String, bool)> {
    vec![
        (
            "a short token no receive issued",
            "AQEBunissuedToken42".to_string(),
            true,
        ),
        ("a single token character", "x".to_string(), true),
        (
            "a token of the encoding's punctuation alone",
            "+/==".to_string(),
            true,
        ),
        (
            "a value carrying a hyphen",
            "no-such-handle".to_string(),
            false,
        ),
        (
            "a value carrying an underscore",
            "no_such_handle".to_string(),
            false,
        ),
        (
            "a value carrying a space",
            "AQEB not a token".to_string(),
            false,
        ),
        (
            "a token longer than any handle a consumer holds",
            "A".repeat(1_025),
            true,
        ),
    ]
}

/// The sentence a row's value earns.
fn expected_message(value: &str, token: bool) -> String {
    match token {
        true => unissued_handle(value),
        false => NOT_A_HANDLE.to_string(),
    }
}

/// Both single-message calls refuse such a value with the class and the sentence its FORM
/// earns, report the class twice the way this `awsQueryCompatible` service does, and leave
/// the queue holding what it held.
#[tokio::test]
async fn a_value_that_is_no_issued_handle_is_refused_by_the_form_it_has() {
    let router = emulator();
    let url = create_ok(&router, "handle-wording", &json!({})).await;
    let _ = ok(
        &router,
        "SendMessage",
        json!({"QueueUrl": &url, "MessageBody": "payload"}),
    )
    .await;
    let before = message_counts(&router, &url).await;

    for (case, value, token) in value_cases() {
        for operation in ["DeleteMessage", "ChangeMessageVisibility"] {
            let mut request = json!({"QueueUrl": &url, "ReceiptHandle": &value});
            if operation == "ChangeMessageVisibility" {
                request["VisibilityTimeout"] = json!(CHANGED_TO);
            }
            let (status, headers, answer) =
                call_with_headers(&router, operation, &request).await;
            let expected = expected_message(&value, token);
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
                (STATUS, CODE.to_string(), expected.clone()),
                "case {operation} on {case}: expected a {STATUS} {CODE} reading \
                 {expected:?}, got {status} with {answer}"
            );
            assert_eq!(
                (
                    error_shape(&answer),
                    headers
                        .get(QUERY_ERROR_HEADER)
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or_default()
                        .to_string(),
                ),
                (SHAPE.to_string(), QUERY_REPORT.to_string()),
                "case {operation} on {case}: expected the modelled shape and its legacy \
                 report, got {answer}"
            );
        }
    }

    let after = message_counts(&router, &url).await;
    assert_eq!(
        after, before,
        "case after every refusal: the queue must still hold what it held, before \
         {before:?} and after {after:?}"
    );

    // The handle a receive DID issue still resolves, so every refusal above is about the
    // value supplied and not about the operation.
    let delivered = messages(
        &ok(
            &router,
            "ReceiveMessage",
            json!({"QueueUrl": &url, "MaxNumberOfMessages": 1, "WaitTimeSeconds": 1}),
        )
        .await,
    );
    let issued = delivered
        .first()
        .and_then(|message| message["ReceiptHandle"].as_str())
        .unwrap_or_default()
        .to_string();
    let (status, _, answer) = call_with_headers(
        &router,
        "DeleteMessage",
        &json!({"QueueUrl": &url, "ReceiptHandle": issued}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the handle a receive issued: expected the delete to be served, got {status} \
         with {answer}"
    );
}

/// A batch entry carrying such a value fails with the same class and the same sentence,
/// reported per entry, while the entry beside it carrying an issued handle is served.
#[tokio::test]
async fn a_batch_entry_carrying_such_a_value_fails_with_the_same_sentence() {
    for operation in ["DeleteMessageBatch", "ChangeMessageVisibilityBatch"] {
        let router = emulator();
        let url = create_ok(&router, "handle-wording-batched", &json!({})).await;
        let _ = ok(
            &router,
            "SendMessage",
            json!({"QueueUrl": &url, "MessageBody": "payload"}),
        )
        .await;
        let delivered = messages(
            &ok(
                &router,
                "ReceiveMessage",
                json!({"QueueUrl": &url, "MaxNumberOfMessages": 1, "WaitTimeSeconds": 1}),
            )
            .await,
        );
        let issued = delivered
            .first()
            .and_then(|message| message["ReceiptHandle"].as_str())
            .unwrap_or_else(|| panic!("case {operation}: the receive must hand over a handle"))
            .to_string();

        let cases = value_cases();
        let mut entries: Vec<Value> = vec![json!({"Id": "issued", "ReceiptHandle": issued})];
        for (index, (_, value, _)) in cases.iter().enumerate() {
            entries.push(json!({"Id": format!("refused-{index}"), "ReceiptHandle": value}));
        }
        if operation == "ChangeMessageVisibilityBatch" {
            for entry in &mut entries {
                entry["VisibilityTimeout"] = json!(CHANGED_TO);
            }
        }

        let answer = ok(
            &router,
            operation,
            json!({"QueueUrl": &url, "Entries": entries}),
        )
        .await;
        let served: Vec<String> = answer
            .get("Successful")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|entry| entry["Id"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            served,
            vec!["issued".to_string()],
            "case {operation}: only the entry carrying an issued handle is served, got \
             {answer}"
        );
        let failed: Vec<(String, String, String)> = answer
            .get("Failed")
            .and_then(Value::as_array)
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
        let expected: Vec<(String, String, String)> = cases
            .iter()
            .enumerate()
            .map(|(index, (_, value, token))| {
                (
                    format!("refused-{index}"),
                    CODE.to_string(),
                    expected_message(value, *token),
                )
            })
            .collect();
        assert_eq!(
            failed, expected,
            "case {operation}: expected every refused entry to carry the sentence its \
             value's form earns, got {answer}"
        );
    }
}

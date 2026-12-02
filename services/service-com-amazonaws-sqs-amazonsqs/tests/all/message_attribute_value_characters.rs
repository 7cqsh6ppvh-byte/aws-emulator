// SPDX-License-Identifier: CC0-1.0

//! Which characters a message attribute's TEXT value may hold, driven over the wire (`POST
//! /` with `X-Amz-Target: AmazonSQS.<Operation>`) through the shared harness in
//! [`super::support`].
//!
//! The rule under test: a value a message attribute carries as text travels in the response
//! document the way the message body does, so it holds only the characters this API admits —
//! `#x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]`, the set
//! `SendMessage` publishes for a message body — and a value holding anything else is refused
//! HTTP 400 `InvalidParameterValue` reading `Message (user) attribute '<name>' value
//! contains invalid binary character '#x<codepoint>'. You must use only the following
//! supported characters: #x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] |
//! [#x10000-#x10FFFF].`, with nothing enqueued. The attribute's NAME and the offending
//! CODEPOINT are the sentence's variable parts; the value itself is never echoed. Bytes
//! carried as `Binary` are not text and are not held to the set.
//!
//! The rows span what the rule generalises over: the CODEPOINT (every published bound and
//! one past it, at both ends of the control range, plus a codepoint inside the range), WHERE
//! in the value it sits (first, last, in the middle), the attribute's declared TYPE (`String`
//! and a `String` with a custom label), the attribute NAME the sentence has to carry, and the
//! OPERATION the attribute arrives on — `SendMessage` and one entry of `SendMessageBatch`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::support::{
    attribute_count, call_with_headers, create_ok, emulator, error_code, error_shape, messages, ok,
    QUERY_ERROR_HEADER,
};

/// The class a parameter-value refusal names in the body — the shape id of the request
/// framework in front of Amazon SQS — the code a client knows it by, the status it carries
/// and the legacy query report it travels under.
const SHAPE: &str = "com.amazon.coral.service#InvalidParameterValueException";
const CODE: &str = "InvalidParameterValue";
const STATUS: u16 = 400;
const QUERY_REPORT: &str = "InvalidParameterValue;Sender";

/// The published set, written out here exactly as the refusal states it, so a sentence that
/// drifts from the one Amazon SQS answers fails this suite.
const SUPPORTED: &str =
    "#x9 | #xA | #xD | [#x20-#xD7FF] | [#xE000-#xFFFD] | [#x10000-#x10FFFF]";

/// The sentence the refusal carries for the attribute called `name` whose value holds
/// `character`.
fn invalid_character_message(name: &str, character: char) -> String {
    format!(
        "Message (user) attribute '{name}' value contains invalid binary character '#x{:X}'. \
         You must use only the following supported characters: {SUPPORTED}.",
        character as u32
    )
}

/// Send one message carrying the attribute `name` of type `data_type` with `value`, and
/// answer the status, the response headers and the parsed body.
async fn send_with_attribute(
    router: &MultiServiceRouter,
    url: &str,
    name: &str,
    data_type: &str,
    value: &str,
) -> (u16, http::HeaderMap, Value) {
    call_with_headers(
        router,
        "SendMessage",
        &json!({
            "QueueUrl": url,
            "MessageBody": "payload",
            "MessageAttributes": {name: {"DataType": data_type, "StringValue": value}},
        }),
    )
    .await
}

/// The codepoints outside the published set, with where in the value each row puts it.
///
/// The catalog walks the set's own bounds: the three control characters it admits are
/// `#x9`, `#xA` and `#xD`, and the first range it admits starts at `#x20` — so `#x0`
/// (one past nothing), `#x8` and `#xB`/`#xC` (the gaps between the admitted controls) and
/// `#x1F` (one below the range's start) are outside it, as is `#x7F`'s neighbour `#x1E`.
fn codepoints_outside_the_set() -> Vec<(&'static str, char, &'static str)> {
    vec![
        ("#x0, the lowest codepoint of all", '\u{0}', "k"),
        ("#x8, one below the admitted #x9", '\u{8}', "tab-neighbour"),
        ("#xB, one above the admitted #xA", '\u{B}', "line-neighbour"),
        ("#xC, one below the admitted #xD", '\u{C}', "return-neighbour"),
        ("#x1E, inside the control gap", '\u{1E}', "control"),
        ("#x1F, one below the admitted #x20", '\u{1F}', "range-floor"),
    ]
}

/// The values a row builds from its codepoint: the character alone, and the same character
/// first, last and in the middle of text that is otherwise fine — the rule is about the
/// value HOLDING it, not about where.
fn values_holding(character: char) -> Vec<(String, String)> {
    vec![
        ("the character alone".to_string(), character.to_string()),
        ("first".to_string(), format!("{character}tail")),
        ("last".to_string(), format!("head{character}")),
        ("in the middle".to_string(), format!("head{character}tail")),
    ]
}

/// A `String` attribute whose value holds a character outside the published set is refused,
/// whichever type label it declares and wherever in the value the character sits, and the
/// message is not enqueued.
#[tokio::test]
async fn an_attribute_value_holding_an_unsupported_character_is_refused() {
    let router = emulator();
    let url = create_ok(&router, "attribute-characters", &json!({})).await;

    for (case, character, name) in codepoints_outside_the_set() {
        for (position, value) in values_holding(character) {
            // "You can also append custom labels": the base type and a labelled one are the
            // same type, so both are held to the set.
            for data_type in ["String", "String.custom"] {
                let (status, headers, answer) =
                    send_with_attribute(&router, &url, name, data_type, &value).await;
                let expected = invalid_character_message(name, character);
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
                    "case {case} {position} of a {data_type} value: expected a {STATUS} \
                     {CODE} reading {expected:?}, got {status} with {answer}"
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
                    "case {case} {position} of a {data_type} value: expected the framework's \
                     shape and the legacy report, got {answer}"
                );
            }
        }
    }

    // Nothing was enqueued for any of them, read back through the queue's own counter.
    let held = attribute_count(&router, &url, "ApproximateNumberOfMessages").await;
    assert_eq!(
        held, 0,
        "case after every refusal: no refused message may be enqueued, got {held}"
    );
}

/// The characters the set DOES admit are taken, and come back on a receive exactly as they
/// were sent — the refusal above is about the set and not about attribute values at large.
#[tokio::test]
async fn an_attribute_value_holding_only_supported_characters_is_taken() {
    let router = emulator();
    let url = create_ok(&router, "attribute-characters-taken", &json!({})).await;

    // The published set's own admitted points: the three controls it names, the floor of its
    // first range, text, a point inside its third range and one in the fourth.
    let values: Vec<(&str, String)> = vec![
        ("the admitted tab", "head\u{9}tail".to_string()),
        ("the admitted newline", "head\u{A}tail".to_string()),
        ("the admitted carriage return", "head\u{D}tail".to_string()),
        ("the floor of the first range", "head\u{20}tail".to_string()),
        ("plain text", "ordinary value".to_string()),
        ("a point inside [#xE000-#xFFFD]", "head\u{FFFC}tail".to_string()),
        (
            "a point inside [#x10000-#x10FFFF]",
            "head\u{1F600}tail".to_string(),
        ),
    ];

    for (index, (case, value)) in values.iter().enumerate() {
        let name = format!("taken{index}");
        let (status, _, answer) = send_with_attribute(&router, &url, &name, "String", value).await;
        assert_eq!(
            status, 200,
            "case {case}: the value holds only supported characters, got {status} with {answer}"
        );
        let delivered = messages(
            &ok(
                &router,
                "ReceiveMessage",
                json!({
                    "QueueUrl": &url,
                    "MaxNumberOfMessages": 1,
                    "WaitTimeSeconds": 1,
                    "MessageAttributeNames": ["All"],
                }),
            )
            .await,
        );
        let carried = delivered
            .first()
            .and_then(|message| message["MessageAttributes"][&name]["StringValue"].as_str())
            .unwrap_or_default();
        assert_eq!(
            carried, value,
            "case {case}: the value must come back as it was sent, got {carried:?}"
        );
        let handle = delivered
            .first()
            .and_then(|message| message["ReceiptHandle"].as_str())
            .unwrap_or_default()
            .to_string();
        let _ = ok(
            &router,
            "DeleteMessage",
            json!({"QueueUrl": &url, "ReceiptHandle": handle}),
        )
        .await;
    }
}

/// One batch entry's attribute is judged by the same rule, and the entry beside it carrying
/// a value of only supported characters is still sent.
#[tokio::test]
async fn a_batch_entry_attribute_is_judged_by_the_same_set() {
    let router = emulator();
    let url = create_ok(&router, "attribute-characters-batched", &json!({})).await;

    let answer = ok(
        &router,
        "SendMessageBatch",
        json!({
            "QueueUrl": &url,
            "Entries": [
                {
                    "Id": "taken",
                    "MessageBody": "payload",
                    "MessageAttributes": {
                        "fine": {"DataType": "String", "StringValue": "ordinary"},
                    },
                },
                {
                    "Id": "refused",
                    "MessageBody": "payload",
                    "MessageAttributes": {
                        "control": {"DataType": "String", "StringValue": "head\u{0}tail"},
                    },
                },
            ],
        }),
    )
    .await;

    let served: Vec<String> = answer["Successful"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| entry["Id"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        served,
        vec!["taken".to_string()],
        "case a batch of both kinds: only the entry whose value is inside the set is sent, \
         got {answer}"
    );
    let failed: Vec<(String, String)> = answer["Failed"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                entry["Id"].as_str().unwrap_or_default().to_string(),
                entry["Message"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        failed,
        vec![(
            "refused".to_string(),
            invalid_character_message("control", '\u{0}')
        )],
        "case a batch of both kinds: the refused entry must carry the sentence the \
         single-message call answers, got {answer}"
    );
    let held = attribute_count(&router, &url, "ApproximateNumberOfMessages").await;
    assert_eq!(
        held, 1,
        "case a batch of both kinds: only the sent entry may be enqueued, got {held}"
    );
}

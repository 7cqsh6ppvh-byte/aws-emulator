// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two readings `Invoke` makes of the CONTENT of a request before
//! anything runs: the `ClientContext` the call carries, and the BYTES of the body it carries.
//!
//! The rules under test:
//!
//! * a `ClientContext` is base64 whose bytes are a JSON OBJECT — the document the runtime
//!   builds `context.client_context` from — so a value that is not base64 and one whose
//!   base64 decodes to anything that is not an object are the SAME refusal: the modelled
//!   `InvalidRequestContentException` (400) carrying one fixed sentence, with nothing of the
//!   value echoed back, and nothing of the function run;
//! * a request body is read as UTF-8 BEFORE its JSON structure is, so a byte no UTF-8
//!   sequence can begin or continue is refused by NAMING that byte in hexadecimal — as the
//!   start byte or the middle byte it is — at the position the reader stopped on having
//!   consumed it, under the two fixed prefixes for the request body and the payload inside
//!   it. The same reading belongs to every operation that takes a payload, so it is asserted
//!   on `Invoke` and on `InvokeAsync`.
//!
//! The rows differ along what each rule generalises over: which half of the client-context
//! rule a value fails (the base64, or the JSON type it decodes to), and which byte a body
//! carries, where it stands and which class of encoding fault it falls in.

use std::sync::Arc;

use base64::Engine as _;

use crate::function_lifecycle::{create_active_function, package_bytes, router_on, send, Answer};

/// The header `Invoke$ClientContext` is bound to
/// (`smithy_query(query="operation", operation="Invoke")`: `X-Amz-Client-Context`).
const CLIENT_CONTEXT_HEADER: &str = "x-amz-client-context";

/// The header `Invoke$InvocationType` is bound to.
const INVOCATION_TYPE_HEADER: &str = "x-amz-invocation-type";

/// What a `ClientContext` carrying no base64-encoded JSON object is refused with: fixed text
/// with no variable part at all.
const INVALID_CLIENT_CONTEXT: &str = "Client context must be a valid Base64-encoded JSON object.";

/// The fixed prefixes a payload refusal carries: the request body, then the payload inside
/// it.
const PARSE_PREFIXES: &str =
    "Could not parse request body into json: Could not parse payload into json: ";

/// What the location clause names in place of the payload: the payload is the caller's, so it
/// is withheld.
const WITHHELD_SOURCE: &str =
    "REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled)";

/// The `message` of a wire error, under either casing the JSON envelope uses.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_else(|| String::from_utf8_lossy(&answer.body).to_string())
}

/// `Invoke` on a function, with the headers the row names and a raw payload.
async fn invoke(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    headers: &[(&str, String)],
    payload: &[u8],
) -> Answer {
    send(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/invocations"),
        "application/octet-stream",
        payload.to_vec(),
        headers,
    )
    .await
}

/// `InvokeAsync` on a function, whose whole body is the `InvokeArgs` payload.
async fn invoke_async(
    router: &smithy_server_runtime::MultiServiceRouter,
    name: &str,
    payload: &[u8],
) -> Answer {
    send(
        router,
        "POST",
        &format!("/2014-11-13/functions/{name}/invoke-async"),
        "application/octet-stream",
        payload.to_vec(),
        &[],
    )
    .await
}

/// The base64 of `text`, as a caller encodes a client context document.
fn encoded(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

#[tokio::test]
async fn a_client_context_that_is_no_base64_encoded_json_object_is_refused() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_active_function(&router, &engine, "client-context", &package_bytes(48)).await;

    // One row per way a value fails the rule: the base64 itself (characters no alphabet
    // holds, padding that does not add up, a value that is not there at all), and — for a
    // value that decodes — each JSON type that is no object, text that is no JSON, and bytes
    // that are no text.
    let refused: &[(&str, String)] = &[
        ("characters no base64 alphabet holds", "not base64!!".to_string()),
        ("base64 whose padding does not add up", "QQ".to_string()),
        ("an empty value", String::new()),
        ("base64 of text that is no JSON", encoded("not json")),
        ("base64 of a JSON array", encoded(r#"[{"custom":{}}]"#)),
        ("base64 of a JSON string", encoded(r#""client""#)),
        ("base64 of a JSON number", encoded("12")),
        ("base64 of a JSON literal", encoded("null")),
        ("base64 of an object left open", encoded(r#"{"custom":"#)),
        (
            "base64 of bytes that are no text",
            base64::engine::general_purpose::STANDARD.encode([0xff_u8, 0xfe, 0x00]),
        ),
    ];

    for (case, value) in refused {
        let answered = invoke(
            &router,
            "client-context",
            &[
                (CLIENT_CONTEXT_HEADER, value.clone()),
                (INVOCATION_TYPE_HEADER, "DryRun".to_string()),
            ],
            b"{}",
        )
        .await;
        assert_eq!(
            answered.status,
            400,
            "case {case:?}: expected the modelled refusal, got {} {}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
        assert!(
            answered
                .error_code()
                .contains("InvalidRequestContentException"),
            "case {case:?}: expected InvalidRequestContentException, got {:?}",
            answered.error_code()
        );
        assert_eq!(
            message(&answered),
            INVALID_CLIENT_CONTEXT,
            "case {case:?}: expected {INVALID_CLIENT_CONTEXT:?}, got {:?}",
            message(&answered)
        );
    }

    // And the values that DO carry a document are not refused: an object is a client context
    // whichever members it holds, and a call that sends no client context at all carries
    // nothing to refuse.
    let served: &[(&str, Option<String>)] = &[
        ("an empty object", Some(encoded("{}"))),
        (
            "the documented members",
            Some(encoded(r#"{"custom":{"k":"v"},"env":{"e":"1"},"client":{"app_title":"t"}}"#)),
        ),
        ("an object with whitespace around it", Some(encoded(" {\"custom\":{}} "))),
        ("no client context at all", None),
    ];
    for (case, value) in served {
        let mut headers = vec![(INVOCATION_TYPE_HEADER, "DryRun".to_string())];
        if let Some(value) = value {
            headers.push((CLIENT_CONTEXT_HEADER, value.clone()));
        }
        let answered = invoke(&router, "client-context", &headers, b"{}").await;
        assert_eq!(
            answered.status,
            204,
            "case {case:?}: expected the dry run's own 204, got {} {}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
    }
}

#[tokio::test]
async fn a_body_byte_that_is_no_utf8_is_refused_by_naming_that_byte() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    create_active_function(&router, &engine, "body-encoding", &package_bytes(48)).await;

    // One row per class and position of an encoding fault: a byte above the last leading byte,
    // a continuation byte on its own, a two-byte sequence closed instead of continued, the same
    // in a member name, a byte on a later line, and the middle-byte faults a two- and a
    // three-byte sequence produce.
    let cases: &[(&str, &[u8], String)] = &[
        (
            "a byte above the last leading byte, inside a string",
            b"{\"u\": \"\xff\"}",
            format!(
                "Invalid UTF-8 start byte 0xff\n at [Source: {WITHHELD_SOURCE}; line: 1, \
                 column: 9]"
            ),
        ),
        (
            "a continuation byte where a value begins",
            b"\x80",
            format!(
                "Invalid UTF-8 start byte 0x80\n at [Source: {WITHHELD_SOURCE}; line: 1, \
                 column: 2]"
            ),
        ),
        (
            "a two-byte sequence closed instead of continued, inside an array",
            b"[\"\xc0\"]",
            format!(
                "Invalid UTF-8 middle byte 0x22\n at [Source: {WITHHELD_SOURCE}; line: 1, \
                 column: 5]"
            ),
        ),
        (
            "the same, in a member name",
            b"{\"\xc1\": 1}",
            format!(
                "Invalid UTF-8 middle byte 0x22\n at [Source: {WITHHELD_SOURCE}; line: 1, \
                 column: 5]"
            ),
        ),
        (
            "an offending byte on the third line",
            b"{\n\n  \"u\": \"\xff\"}",
            format!(
                "Invalid UTF-8 start byte 0xff\n at [Source: {WITHHELD_SOURCE}; line: 3, \
                 column: 10]"
            ),
        ),
        (
            "a two-byte sequence a letter follows",
            b"{\"u\": \"\xc3A\"}",
            format!(
                "Invalid UTF-8 middle byte 0x41\n at [Source: {WITHHELD_SOURCE}; line: 1, \
                 column: 10]"
            ),
        ),
        (
            "a three-byte sequence whose second continuation is a letter",
            b"{\"u\": \"\xe2\x82A\"}",
            format!(
                "Invalid UTF-8 middle byte 0x41\n at [Source: {WITHHELD_SOURCE}; line: 1, \
                 column: 11]"
            ),
        ),
    ];

    for (case, payload, diagnostic) in cases {
        // The reading belongs to the SERVICE and not to one operation: both operations that
        // take a payload answer the same sentence for the same bytes.
        let invoked = invoke(
            &router,
            "body-encoding",
            &[(INVOCATION_TYPE_HEADER, "DryRun".to_string())],
            payload,
        )
        .await;
        let queued = invoke_async(&router, "body-encoding", payload).await;
        for (operation, answered) in [("Invoke", &invoked), ("InvokeAsync", &queued)] {
            assert_eq!(
                answered.status,
                400,
                "case {case:?} ({operation}): expected the modelled refusal, got {} {}",
                answered.status,
                String::from_utf8_lossy(&answered.body)
            );
            assert!(
                answered
                    .error_code()
                    .contains("InvalidRequestContentException"),
                "case {case:?} ({operation}): expected InvalidRequestContentException, got {:?}",
                answered.error_code()
            );
            assert_eq!(
                message(answered),
                format!("{PARSE_PREFIXES}{diagnostic}"),
                "case {case:?} ({operation}): expected the prefixes and the named byte, got {:?}",
                message(answered)
            );
        }
    }

    // A body whose bytes ARE UTF-8 is not refused for its encoding, including one carrying
    // text outside the basic plane, and neither is one that merely ends inside a sequence —
    // no byte of that is invalid, so what it is refused for is the input running out.
    let text = invoke(
        &router,
        "body-encoding",
        &[(INVOCATION_TYPE_HEADER, "DryRun".to_string())],
        "{\"u\": \"héllo ✓ 𝄞\"}".as_bytes(),
    )
    .await;
    assert_eq!(
        text.status,
        204,
        "a body that is UTF-8 must not be refused, got {} {}",
        text.status,
        String::from_utf8_lossy(&text.body)
    );
    let truncated = invoke(
        &router,
        "body-encoding",
        &[(INVOCATION_TYPE_HEADER, "DryRun".to_string())],
        b"{\"u\": \"\xc3",
    )
    .await;
    let reported = message(&truncated);
    assert!(
        reported.starts_with(&format!(
            "{PARSE_PREFIXES}Unexpected end-of-input: expected close marker for String"
        )),
        "a body ending inside a sequence must be refused for the input running out, got \
         {reported:?}"
    );
}

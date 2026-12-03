// SPDX-License-Identifier: CC0-1.0

//! The members of `TestState` whose `@length` bounds a PAYLOAD SIZE, driven over this
//! service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.TestState`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: the bound on a DOCUMENT this service carries is a size in UTF-8
//! BYTES, and that is a property of the document SHAPE rather than of one member — "Length
//! constraints apply to the payload size, and are expressed as bytes in UTF-8 encoding" is
//! documented of the shape an execution's `input` carries
//! (`smithy_query(query="doc",shape="StartExecutionInput",member="input")`), and the state
//! under test carries the SAME shape in `input`, `variables`, `context` and its mock's
//! `result` (`smithy_query(query="operation",operation="TestState")`: each targets
//! `SensitiveData`, `@length` 0..262144). So each of them is measured in bytes, and a
//! value past the bound is refused with the requirement about that SIZE. The value itself
//! never appears: every one of these members is `@sensitive`, so the clause names the
//! member and the requirement and states no value at all.
//!
//! The rows span what the rule generalises over: which member carries the payload (a
//! top-level one, and the mocked result nested inside its own structure), and HOW the value
//! sits against the bound — inside it, exactly on it, one byte past it, and the two cases a
//! character count cannot tell apart from those (a multi-byte document of fewer CHARACTERS
//! than the bound whose UTF-8 encoding is past it, and one whose encoding is inside it).
//!
//! The harness (`Emulator`, `error_code`) is the one `state_machine_lifecycle` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{error_code, Emulator};

/// The modelled maximum of the document shape (`@length` 0..262144), which is the number
/// of UTF-8 bytes one of these members may hold.
const MAX_PAYLOAD_BYTES: usize = 262_144;

/// The one state every row tests, which succeeds whatever these members carry when they
/// are inside their bound.
const STATE: &str = r#"{"Type":"Pass","Result":{"ok":true},"End":true}"#;

/// The state the rows carrying a MOCK test: a mocked invocation is a `Task`'s, and a
/// `context` "may only be specified if a mock is specified in the same request", so both
/// of those rows run this one.
const MOCKED_TASK: &str = r#"{"Type":"Task","Resource":"arn:aws:states:::lambda:invoke","Parameters":{"FunctionName":"summer"},"End":true}"#;

/// The envelope and clause a refusal of a payload past that bound states.
fn expected_message(member: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: Member \
         must have size less than or equal to {MAX_PAYLOAD_BYTES} bytes in UTF-8 encoding"
    )
}

/// A JSON document of exactly `bytes` UTF-8 bytes whose padding is ASCII, so its character
/// count and its byte count are the same.
fn ascii_document(bytes: usize) -> String {
    let wrapper = r#"{"p":""}"#;
    format!(
        r#"{{"p":"{}"}}"#,
        "x".repeat(bytes.saturating_sub(wrapper.len()))
    )
}

/// A JSON document of exactly `bytes` UTF-8 bytes whose padding is a two-byte character,
/// so it carries about half as many CHARACTERS as bytes.
fn multi_byte_document(bytes: usize) -> String {
    let wrapper = r#"{"p":""}"#;
    let document = format!(
        r#"{{"p":"{}"}}"#,
        "ä".repeat(bytes.saturating_sub(wrapper.len()) / 2)
    );
    assert_eq!(
        document.len(),
        bytes,
        "the padding fills the document to {bytes} bytes, got {}",
        document.len()
    );
    document
}

/// The request that carries `document` at `member`, with whatever else that member needs
/// beside it: a `context` "may only be specified if a mock is specified in the same
/// request", and a mocked result sits inside the `mock` structure.
fn request(member: &str, document: &str) -> Value {
    match member {
        // "NONE: No validation is performed" — the mocked result these rows carry is a
        // document of padding rather than the invoked API's own answer, and what the row
        // is about is the SIZE of it.
        "mock.result" => json!({
            "definition": MOCKED_TASK,
            "mock": { "result": document, "fieldValidationMode": "NONE" },
        }),
        "context" => json!({
            "definition": MOCKED_TASK,
            "context": document,
            "mock": { "result": r#"{"Payload":{"sum":1}}"#, "fieldValidationMode": "NONE" },
        }),
        other => {
            let mut body = json!({ "definition": STATE });
            body[other] = json!(document);
            body
        }
    }
}

/// Each payload member of a tested state is measured in UTF-8 bytes, and one byte past its
/// bound is refused with the requirement about that size and with no value echoed.
#[tokio::test]
async fn a_tested_states_documents_are_bounded_by_their_size_in_utf8_bytes() {
    let emulator = Emulator::new();

    for member in ["input", "variables", "context", "mock.result"] {
        // (case, the document, accepted?)
        let documents: Vec<(String, String, bool)> = vec![
            (
                "a document well inside the bound".to_string(),
                ascii_document(512),
                true,
            ),
            (
                "a document exactly on the bound".to_string(),
                ascii_document(MAX_PAYLOAD_BYTES),
                true,
            ),
            (
                "a document one byte past the bound".to_string(),
                ascii_document(MAX_PAYLOAD_BYTES + 1),
                false,
            ),
            (
                // Fewer CHARACTERS than the bound, more BYTES: the case a character count
                // cannot tell from an accepted document.
                "a two-byte-character document past the bound in bytes".to_string(),
                multi_byte_document(MAX_PAYLOAD_BYTES + 2),
                false,
            ),
            (
                "a two-byte-character document inside the bound in bytes".to_string(),
                multi_byte_document(MAX_PAYLOAD_BYTES),
                true,
            ),
        ];

        for (document_case, document, accepted) in documents {
            let case = format!("{member} carrying {document_case}");
            let (status, answer) = emulator.call("TestState", &request(member, &document)).await;
            if accepted {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a document inside its bound is served, got {status} with a \
                     body of {} bytes",
                    answer.to_string().len()
                );
                continue;
            }
            let expected = expected_message(member);
            assert_eq!(
                (
                    status,
                    error_code(&answer).as_str(),
                    answer.get("message").and_then(Value::as_str)
                ),
                (400, "ValidationException", Some(expected.as_str())),
                "case {case:?}: expected {expected:?}, got {status} with a body of {} bytes",
                answer.to_string().len()
            );
            // The document itself is withheld, however long it was: nothing of a
            // `@sensitive` member travels back out.
            let message = answer
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                !message.contains(&document[..64.min(document.len())]),
                "case {case:?}: expected the document to be withheld, got a message of {} \
                 characters",
                message.len()
            );
        }
    }
}

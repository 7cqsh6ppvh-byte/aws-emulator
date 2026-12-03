// SPDX-License-Identifier: CC0-1.0

//! What `InvokeCodeInterpreter` answers when the invoked tool is given arguments its own
//! rules do not admit.
//!
//! THE RULES under test:
//!
//! 1. The refusal is the modelled 400 `ValidationException` carrying `message` ALONE.
//!    `reason` classifies a modelled request MEMBER that failed its constraints and
//!    `fieldList` names those members; a tool's required-argument rule is checked after the
//!    request walk has already found every member of the request well formed, so neither
//!    has anything to carry.
//! 2. The sentence states the TOOL's own rule rather than the one field that happens to be
//!    absent: `executeCode` names both of the fields it cannot run without whichever of
//!    them the call left out, and a `content` entry names its path and the one-of that
//!    carries its bytes. A member the MODEL declares required and the request does not
//!    state at all is a different thing: the request walk refuses that one, naming the
//!    member and classifying it.
//! 3. The refusal comes BEFORE the tool runs, so a refused call leaves the session's
//!    workspace exactly as it was — it is never answered as an event-stream success.
//!
//! The rows span the tools that take arguments, which of their required arguments is
//! missing (each one on its own, and all of them at once by sending no arguments at all),
//! and, for the `content` list, each way one entry can fail to describe a file: no path, no
//! bytes, and both members that carry bytes.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so what is asserted is the body a client parses.

use serde_json::{json, Value};

use super::code_interpreter_tools::{emulator, invoke, is_error, result_event, start_session};

/// The modelled error code every row answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The sentence a call that states neither of `executeCode`'s required arguments, or only
/// one of them, is refused with.
const CODE_AND_LANGUAGE: &str = "code and language fields are required in argument.";

/// The sentence a `content` entry that describes no file to write is refused with.
const PATH_AND_ONE_OF: &str = "path field and one of (text, blob) field is required in content.";

/// The members a modelled `ValidationException` body carries beyond the JSON error
/// envelope's own `__type` discriminator.
fn carried_members(body: &Value) -> Vec<String> {
    body.as_object()
        .map(|members| {
            members
                .keys()
                .filter(|name| name.as_str() != "__type")
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// One row: the case, the tool invoked, the arguments sent, and the sentence the refusal
/// must carry.
type Row = (&'static str, &'static str, Value, &'static str);

/// Every tool-argument refusal is a 400 `ValidationException` carrying the sentence of the
/// tool's own rule and nothing else.
#[tokio::test]
async fn a_tool_argument_refusal_carries_the_rules_sentence_and_nothing_else() {
    let (router, _engine) = emulator();
    let session = start_session(&router, json!({})).await;

    let rows: Vec<Row> = vec![
        (
            "execute-code-with-no-code",
            "executeCode",
            json!({"language": "javascript"}),
            CODE_AND_LANGUAGE,
        ),
        (
            "execute-code-with-no-language",
            "executeCode",
            json!({"code": "1 + 1"}),
            CODE_AND_LANGUAGE,
        ),
        (
            "execute-code-with-neither",
            "executeCode",
            json!({"clearContext": true}),
            CODE_AND_LANGUAGE,
        ),
        (
            "execute-code-with-no-arguments-at-all",
            "executeCode",
            Value::Null,
            CODE_AND_LANGUAGE,
        ),
        (
            "execute-command-with-no-command",
            "executeCommand",
            json!({}),
            "command field is required in argument.",
        ),
        (
            "start-command-execution-with-no-command",
            "startCommandExecution",
            json!({}),
            "command field is required in argument.",
        ),
        (
            "read-files-with-no-paths",
            "readFiles",
            json!({}),
            "paths field is required in argument.",
        ),
        (
            "remove-files-with-no-paths",
            "removeFiles",
            json!({}),
            "paths field is required in argument.",
        ),
        (
            "write-files-with-no-content",
            "writeFiles",
            json!({}),
            "content field is required in argument.",
        ),
        (
            "write-files-with-an-empty-content-list",
            "writeFiles",
            json!({"content": []}),
            "content field is required in argument.",
        ),
        (
            "write-files-content-entry-with-an-empty-path",
            "writeFiles",
            json!({"content": [{"path": "", "text": "hello"}]}),
            PATH_AND_ONE_OF,
        ),
        (
            "write-files-content-entry-with-an-empty-path-and-no-bytes",
            "writeFiles",
            json!({"content": [{"path": ""}]}),
            PATH_AND_ONE_OF,
        ),
        (
            "write-files-content-entry-with-neither-text-nor-blob",
            "writeFiles",
            json!({"content": [{"path": "notes.txt"}]}),
            PATH_AND_ONE_OF,
        ),
        (
            "write-files-content-entry-with-both-text-and-blob",
            "writeFiles",
            // `blob` is modelled as a blob, which restJson1 carries base64-encoded.
            json!({"content": [{"path": "notes.txt", "text": "hello", "blob": "aGVsbG8="}]}),
            PATH_AND_ONE_OF,
        ),
        (
            "write-files-second-entry-describes-no-file",
            "writeFiles",
            json!({"content": [
                {"path": "first.txt", "text": "first"},
                {"path": "second.txt"},
            ]}),
            PATH_AND_ONE_OF,
        ),
        (
            "get-task-with-no-task-id",
            "getTask",
            json!({}),
            "taskId field is required in argument.",
        ),
        (
            "stop-task-with-no-task-id",
            "stopTask",
            json!({}),
            "taskId field is required in argument.",
        ),
    ];

    for (case, tool, arguments, expected_message) in rows {
        let refused = invoke(&router, Some(&session), tool, arguments).await;
        let body = refused.json();
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {body:?}",
            refused.status
        );
        assert_eq!(
            refused.error_code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?} with {body:?}",
            refused.error_code()
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected_message),
            "case {case:?}: expected the tool's own rule, got {body:?}"
        );
        assert_eq!(
            carried_members(&body),
            vec!["message".to_string()],
            "case {case:?}: expected the message alone, got {body:?}"
        );
    }

    // Nothing any refused call named reached the workspace: the session still holds no
    // file at all, so no refusal was answered as a partial write.
    let listed = invoke(&router, Some(&session), "listFiles", json!({})).await;
    let result = result_event("the-workspace-after-every-refusal", &listed);
    assert!(
        !is_error(&result),
        "the workspace must still be readable, got {result}"
    );
    assert_eq!(
        result.get("content").and_then(Value::as_array),
        Some(&Vec::new()),
        "a refused tool call must write nothing, got {result}"
    );
}

/// The boundary of the first rule: an entry that states no `path` MEMBER at all breaks the
/// constraint the model itself declares on `InputContentBlock` (`path` is `@required`), so
/// the request walk refuses it as the member-level failure it is — naming the member and
/// classifying it — before the tool is reached.
#[tokio::test]
async fn an_entry_stating_no_path_member_is_refused_as_the_required_member_it_is() {
    let (router, _engine) = emulator();
    let session = start_session(&router, json!({})).await;

    for (case, arguments) in [
        (
            "an-entry-with-no-member-at-all",
            json!({"content": [{}]}),
        ),
        (
            "an-entry-carrying-bytes-but-no-path",
            json!({"content": [{"text": "hello"}]}),
        ),
    ] {
        let refused = invoke(&router, Some(&session), "writeFiles", arguments).await;
        let body = refused.json();
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {body:?}",
            refused.status
        );
        assert_eq!(
            refused.error_code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?} with {body:?}",
            refused.error_code()
        );
        let message = body.get("message").and_then(Value::as_str).unwrap_or_default();
        assert!(
            message.contains("path") && message.contains("must not be null"),
            "case {case:?}: expected the refusal to name the required member, got {message:?}"
        );
        assert_eq!(
            body.get("reason").and_then(Value::as_str),
            Some("FieldValidationFailed"),
            "case {case:?}: a modelled member at fault is classified, got {body:?}"
        );
    }
}

/// The other half of the first rule: a call whose arguments the tool DOES admit is served,
/// so the refusals above are about the arguments and not about the tool being reachable.
#[tokio::test]
async fn the_same_tools_are_served_once_their_arguments_are_stated() {
    let (router, _engine) = emulator();
    let session = start_session(&router, json!({})).await;

    let written = invoke(
        &router,
        Some(&session),
        "writeFiles",
        json!({"content": [
            {"path": "notes.txt", "text": "hello"},
            {"path": "data/bytes.bin", "blob": "aGVsbG8="},
        ]}),
    )
    .await;
    let result = result_event("write-two-entries", &written);
    assert!(
        !is_error(&result),
        "a content list whose entries each describe a file must be written, got {result}"
    );

    let read = invoke(
        &router,
        Some(&session),
        "readFiles",
        json!({"paths": ["notes.txt", "data/bytes.bin"]}),
    )
    .await;
    let result = result_event("read-both-back", &read);
    assert!(
        !is_error(&result),
        "both written files must read back, got {result}"
    );
    let blocks = result
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        blocks.len(),
        2,
        "expected one block per file read back, got {result}"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! The bounds `PutInvocationStep` holds a step's CONTENT to, asserted end-to-end over the
//! `MultiServiceRouter` the production emulator serves with (the harness in
//! [`crate::sessions`]).
//!
//! THE RULE UNDER TEST: the payload of an invocation step is bounded by the shape the model
//! declares for it — `BedrockSessionContentBlocks` is `@length` min 1 and a content block's
//! `text` is a `String` of `@length` min 1
//! (`smithy_query(query="shape",shape="BedrockSessionContentBlock")`) — so a write that
//! breaks either bound is refused with the modelled `ValidationException` (HTTP 400) stating
//! the constraint clause, and NOTHING is stored for it: the step count the session reports
//! afterwards counts only the writes that were served.
//!
//! The rows span what the rule generalises over: which bound is broken (the list's or a
//! block's text), WHERE in the list the empty block sits, how many blocks break it at once,
//! and the shortest text the bound admits, which is served.

use serde_json::{json, Value};

use crate::sessions::{call, create_invocation, create_session, date_time, error_code, label, router};

/// The instant every step below carries, as epoch seconds.
const STEP_TIME: i64 = 1_783_501_811;

/// Write one step, answering `(status, body)`.
async fn put_step(
    router: &smithy_server_runtime::MultiServiceRouter,
    session_id: &str,
    invocation_id: &str,
    payload: Value,
) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/sessions/{}/invocationSteps/", label(session_id)),
        json!({
            "invocationIdentifier": invocation_id,
            "invocationStepTime": date_time(STEP_TIME),
            "payload": payload,
        }),
    )
    .await
}

/// How many steps the invocation holds, read back through `ListInvocationSteps`.
async fn stored_step_count(
    router: &smithy_server_runtime::MultiServiceRouter,
    session_id: &str,
    invocation_id: &str,
) -> usize {
    let (status, listed) = call(
        router,
        "POST",
        &format!("/sessions/{}/invocationSteps/", label(session_id)),
        json!({ "invocationIdentifier": invocation_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListInvocationSteps: expected 200, got {status} {listed:?}"
    );
    listed["invocationStepSummaries"]
        .as_array()
        .unwrap_or_else(|| panic!("ListInvocationSteps: no summaries in {listed:?}"))
        .len()
}

/// The clause the constraint walk states for a value shorter than a `@length` minimum of one,
/// at `member`, with the value `value` — `None` for a member whose value this service does
/// not disclose, which is every content block (the model marks one `@sensitive`).
fn too_short(member: &str, value: Option<&str>) -> String {
    match value {
        Some(shown) => format!(
            "Value '{shown}' at '{member}' failed to satisfy constraint: Member must have \
             length greater than or equal to 1"
        ),
        None => format!(
            "Value at '{member}' failed to satisfy constraint: Member must have length \
             greater than or equal to 1"
        ),
    }
}

/// One clause inside the envelope the framework counts refusals in.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

#[tokio::test]
async fn a_step_whose_content_breaks_its_modelled_bounds_is_refused_and_not_stored() {
    let router = router();
    let (session_id, _) = create_session(&router, Value::Null).await;
    let invocation_id = create_invocation(&router, &session_id, json!({})).await;

    // (case, the payload sent, the whole message the refusal must state)
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "one block whose text carries nothing",
            json!({ "contentBlocks": [{ "text": "" }] }),
            one_error(&too_short("payload.contentBlocks.1.member.text", None)),
        ),
        (
            "the second of two blocks is empty",
            json!({ "contentBlocks": [{ "text": "the first" }, { "text": "" }] }),
            one_error(&too_short("payload.contentBlocks.2.member.text", None)),
        ),
        (
            "the last of three blocks is empty",
            json!({
                "contentBlocks": [
                    { "text": "one" }, { "text": "two" }, { "text": "" },
                ],
            }),
            one_error(&too_short("payload.contentBlocks.3.member.text", None)),
        ),
        (
            "two of three blocks are empty, so both clauses are stated",
            json!({
                "contentBlocks": [{ "text": "" }, { "text": "two" }, { "text": "" }],
            }),
            format!(
                "2 validation errors detected: {}; {}",
                too_short("payload.contentBlocks.1.member.text", None),
                too_short("payload.contentBlocks.3.member.text", None)
            ),
        ),
        (
            "no content block at all",
            json!({ "contentBlocks": [] }),
            one_error(&too_short("payload.contentBlocks", Some("[]"))),
        ),
    ];

    for (case, payload, message) in rows {
        let (status, refused) = put_step(&router, &session_id, &invocation_id, payload).await;
        assert_eq!(
            (status, error_code(&refused)),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {refused:?}"
        );
        assert_eq!(
            refused["message"].as_str().unwrap_or_default(),
            message,
            "case {case:?}: expected the constraint clause, got {refused:?}"
        );
        assert_eq!(
            stored_step_count(&router, &session_id, &invocation_id).await,
            0,
            "case {case:?}: a refused write must store no step"
        );
    }

    // The shortest text the bound admits is served, and IS stored — so the refusals above
    // are about the bound and not about writing a step at all.
    let (status, written) = put_step(
        &router,
        &session_id,
        &invocation_id,
        json!({ "contentBlocks": [{ "text": "x" }] }),
    )
    .await;
    assert_eq!(
        status, 201,
        "a one-character text is the shortest the bound admits: expected 201, got {status} \
         {written:?}"
    );
    assert_eq!(
        stored_step_count(&router, &session_id, &invocation_id).await,
        1,
        "the served write must be the one step the invocation holds"
    );
}

// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `StopTelemetryQuerySession`: terminating a telemetry query
//! session the caller holds.
//!
//! Every call goes through a real operation handler holding the SAME shared engine the
//! router hands every service, so a stop is observable by the listing that runs next, and
//! the harness is the one `view_lifecycle` builds for the session surface.
//!
//! The suite asserts the RULES rather than one recorded exchange:
//!
//! * a stop terminates the session its `sessionId` names among the ones the CALLING
//!   principal started — the model doc reads "Terminates the specified session. After a
//!   session is stopped it cannot be reused" — so the session stops being one the caller
//!   holds: `ListTelemetryQuerySessions` reports it no longer, and the name it was
//!   started under is the caller's to take again;
//! * the operation is `@idempotent`, so a stop repeated on a session already stopped
//!   succeeds again, rather than reporting the session gone;
//! * a `sessionId` the caller holds no session under — one nothing was ever minted under,
//!   or one another principal holds — resolves to nothing: `ResourceNotFoundException`
//!   (404) whose message is the one sentence this service words a missing resource with;
//! * a stop touches only the session it names: every other session the caller holds, and
//!   every session another caller holds, is left exactly as it was.
//!
//! Each assertion names its case and the actual value, so a failure identifies the row of
//! the table that broke.

use std::sync::Arc;

use aws_smithy_schema::codec::Codec;
use aws_smithy_schema_server::{CborCodec, DeserializableStruct};
use smithy_server_runtime::Operation;

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::stop_telemetry_query_session::{
    StopTelemetryQuerySession, StopTelemetryQuerySessionError,
};
use omni::ops::types::{
    ListTelemetryQuerySessionsInput, SessionSummary, StopTelemetryQuerySessionInput,
    StopTelemetryQuerySessionOutput, STOP_TELEMETRY_QUERY_SESSION_INPUT_SCHEMA,
};
use omni::state::QUERY_SESSION_NOT_FOUND_MESSAGE;

use super::validation_message_wording::error_envelope;
use super::view_lifecycle::{
    expect_modelled_error, is_modelled_session_id, session_name_cases, signed_request_parts_for,
    Omni, ACCESS_KEY_ID, OTHER_ACCESS_KEY_ID,
};

/// `StopTelemetryQuerySession`, signed by `access_key_id`, through the operation handler
/// that holds the suite's shared engine.
async fn stop_session_signed_by(
    omni: &Omni,
    access_key_id: &str,
    session_id: &str,
) -> Result<StopTelemetryQuerySessionOutput, StopTelemetryQuerySessionError> {
    let parts = signed_request_parts_for(access_key_id);
    StopTelemetryQuerySession::new(Arc::clone(omni.engine()))
        .handle(
            StopTelemetryQuerySessionInput {
                session_id: session_id.to_string(),
            },
            &omni.ctx_with(&parts),
        )
        .await
}

/// `StopTelemetryQuerySession`, signed by the suite's own principal.
async fn stop_session(
    omni: &Omni,
    session_id: &str,
) -> Result<StopTelemetryQuerySessionOutput, StopTelemetryQuerySessionError> {
    stop_session_signed_by(omni, ACCESS_KEY_ID, session_id).await
}

/// The summary the caller's listing reports for `session_id`, or `None` when the caller
/// holds no session under it.
async fn listed_session(
    omni: &Omni,
    access_key_id: &str,
    session_id: &str,
) -> Option<SessionSummary> {
    omni.list_sessions_signed_by(access_key_id, &ListTelemetryQuerySessionsInput::default())
        .await
        .unwrap_or_else(|error| panic!("ListTelemetryQuerySessions failed: {error:?}"))
        .sessions
        .into_iter()
        .find(|summary| summary.session_id == session_id)
}

#[tokio::test]
async fn a_stop_terminates_the_callers_session_and_repeats_on_it() {
    let omni = Omni::new();
    // The rows are the names a start may carry — including no name at all — because the
    // stop addresses the session by the id the start minted, whatever it was named.
    for (case, session_name) in session_name_cases() {
        let started = omni
            .start_session(session_name.as_deref())
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: StartTelemetryQuerySession failed: {error:?}")
            });
        assert!(
            is_modelled_session_id(&started.session_id),
            "case {case:?}: the minted session id must have the form the model fixes, got {:?}",
            started.session_id
        );
        let before = listed_session(&omni, ACCESS_KEY_ID, &started.session_id)
            .await
            .unwrap_or_else(|| {
                panic!("case {case:?}: the started session must be the caller's to stop")
            });
        assert_eq!(
            before.session_name.as_deref(),
            session_name.as_deref(),
            "case {case:?}: the open session carries the name the start gave it, got {:?}",
            before.session_name
        );

        stop_session(&omni, &started.session_id)
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: StopTelemetryQuerySession failed: {error:?}")
            });

        // The session is terminated, so it is not one the caller holds any more.
        let after = listed_session(&omni, ACCESS_KEY_ID, &started.session_id).await;
        assert!(
            after.is_none(),
            "case {case:?}: a terminated session is reported no longer, got {after:?}"
        );

        // `@idempotent`: the stop repeated on a session already stopped succeeds again,
        // and the session stays terminated.
        for repeat in 1..=2 {
            stop_session(&omni, &started.session_id)
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: repeat {repeat} of the stop failed: {error:?}")
                });
            let again = listed_session(&omni, ACCESS_KEY_ID, &started.session_id).await;
            assert!(
                again.is_none(),
                "case {case:?}: repeat {repeat} must leave the session terminated, got \
                 {again:?}"
            );
        }

        // A name identifies a session among the ones the caller HOLDS, so the name a
        // terminated session was started under is free again.
        if let Some(session_name) = session_name.as_deref() {
            let restarted = omni
                .start_session(Some(session_name))
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "case {case:?}: the name of a terminated session is the caller's to \
                         take again: {error:?}"
                    )
                });
            assert_ne!(
                restarted.session_id, started.session_id,
                "case {case:?}: a start mints its own session rather than reviving the \
                 terminated one, got {:?}",
                restarted.session_id
            );
            // And the one the second start minted is open, so the listing reports it.
            assert!(
                listed_session(&omni, ACCESS_KEY_ID, &restarted.session_id)
                    .await
                    .is_some(),
                "case {case:?}: the session the second start minted must be the caller's, \
                 got none under {:?}",
                restarted.session_id
            );
        }
    }
}

#[tokio::test]
async fn a_session_id_the_caller_holds_nothing_under_is_refused() {
    let omni = Omni::new();
    // A session another principal started, so an id that IS a live session is still none
    // of this caller's.
    let theirs = omni
        .start_session_signed_by(OTHER_ACCESS_KEY_ID, Some("theirs-only"))
        .await
        .expect("the other caller's start succeeds");
    // One of the caller's own, so the store is not empty when a miss is reported.
    let mine = omni
        .start_session(Some("mine-only"))
        .await
        .expect("the caller's own start succeeds");

    // The rows span the `sessionId` class the model admits (`@length(1..64)`,
    // `^[a-z0-9-]+$`, from
    // `smithy_query(query="operation",operation="StopTelemetryQuerySession")`): both
    // published length bounds, the forms its character class allows, a well-formed id one
    // character away from one the caller does hold, and the id of a session another
    // principal holds — which is a live session, and still none of this caller's.
    let cases: Vec<(String, String)> = vec![
        (
            "the shortest id the model admits".to_string(),
            "a".to_string(),
        ),
        ("a digits-only id".to_string(), "20260101".to_string()),
        (
            "a canonical uuid nothing was minted under".to_string(),
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "the caller's own id with its last character flipped".to_string(),
            flip_last_character(&mine.session_id),
        ),
        (
            "the longest id the model admits".to_string(),
            "s".repeat(64),
        ),
        (
            "a session another principal holds".to_string(),
            theirs.session_id.clone(),
        ),
    ];

    for (case, session_id) in &cases {
        // Over the wire, so the status, the error code AND the message are the facts a
        // client reads.
        let (status, body) = omni
            .over_the_wire(
                "StopTelemetryQuerySession",
                STOP_TELEMETRY_QUERY_SESSION_INPUT_SCHEMA,
                &StopTelemetryQuerySessionInput {
                    session_id: session_id.clone(),
                },
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: an id the caller holds no session under must be refused with \
             404, got {status}"
        );
        let (code, message) = error_envelope(case, &body);
        assert_eq!(
            code, "ResourceNotFoundException",
            "case {case:?}: expected the modelled ResourceNotFoundException, got {code:?}"
        );
        assert_eq!(
            message, QUERY_SESSION_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the service's wording for a missing resource, got \
             {message:?}"
        );
        // The sentence itself, spelled out once rather than only compared against the
        // constant the handler carries, so the WORDING is a checked fact.
        assert_eq!(
            message, "The specified resource does not exist.",
            "case {case:?}: expected the service's own wording, got {message:?}"
        );
        // And through the handler, so the modelled error channel carries the same refusal.
        expect_modelled_error(
            case,
            stop_session(&omni, session_id).await,
            404,
            "ResourceNotFoundException",
        );
    }

    // A refused stop changed nothing: each caller still holds the session it started, and
    // the owner of the session a stranger asked to stop can still stop it.
    assert!(
        listed_session(&omni, ACCESS_KEY_ID, &mine.session_id)
            .await
            .is_some(),
        "a refused stop must leave the caller's own session, got none under {:?}",
        mine.session_id
    );
    stop_session_signed_by(&omni, OTHER_ACCESS_KEY_ID, &theirs.session_id)
        .await
        .expect("the owner of a session may stop it after a stranger was refused");
}

#[tokio::test]
async fn a_stop_touches_only_the_session_it_names() {
    let omni = Omni::new();
    // Three of the caller's own and one another principal holds, so the rows below can
    // tell "the session the stop named" from "every other session in the store".
    let mut mine: Vec<String> = Vec::new();
    for index in 0..3 {
        mine.push(
            omni.start_session(Some(&format!("session-{index}")))
                .await
                .unwrap_or_else(|error| panic!("the start of session {index} failed: {error:?}"))
                .session_id,
        );
    }
    let theirs = omni
        .start_session_signed_by(OTHER_ACCESS_KEY_ID, Some("theirs-only"))
        .await
        .expect("the other caller's start succeeds")
        .session_id;

    let before: Vec<SessionSummary> = omni
        .list_sessions(&ListTelemetryQuerySessionsInput::default())
        .await
        .expect("the caller's listing succeeds")
        .sessions;

    // The middle one, so neither the first nor the last position is what makes the rule
    // hold.
    let stopped_id = mine[1].clone();
    stop_session(&omni, &stopped_id)
        .await
        .expect("the caller's own session is stopped");

    let after: Vec<SessionSummary> = omni
        .list_sessions(&ListTelemetryQuerySessionsInput::default())
        .await
        .expect("the caller's listing succeeds")
        .sessions;
    let expected_order: Vec<&str> = before
        .iter()
        .map(|summary| summary.session_id.as_str())
        .filter(|session_id| *session_id != stopped_id)
        .collect();
    let order_after: Vec<&str> = after
        .iter()
        .map(|summary| summary.session_id.as_str())
        .collect();
    assert_eq!(
        order_after, expected_order,
        "a stop must leave every other session the caller holds, in start order, got \
         {order_after:?}"
    );

    for summary_after in &after {
        let case = summary_after.session_id.clone();
        let summary_before = before
            .iter()
            .find(|summary| summary.session_id == case)
            .unwrap_or_else(|| panic!("case {case:?}: a listing reports no session it did not hold"));
        assert_eq!(
            (
                summary_after.session_name.clone(),
                summary_after.created_at,
                summary_after.last_activity_at
            ),
            (
                summary_before.session_name.clone(),
                summary_before.created_at,
                summary_before.last_activity_at
            ),
            "case {case:?}: a stop must leave every session it did not name, got \
             {summary_after:?}"
        );
    }

    // The other principal's session is untouched too, and its owner can still stop it.
    assert!(
        listed_session(&omni, OTHER_ACCESS_KEY_ID, &theirs)
            .await
            .is_some(),
        "another caller's session must survive this caller's stop, got none under {theirs:?}"
    );
    stop_session_signed_by(&omni, OTHER_ACCESS_KEY_ID, &theirs)
        .await
        .expect("the other caller stops its own session");
}

#[tokio::test]
async fn a_stop_over_the_wire_answers_the_modelled_success() {
    let omni = Omni::new();
    let started = omni
        .start_session(Some("over-the-wire-stop"))
        .await
        .expect("the start succeeds");

    // Twice over the wire: the second is the `@idempotent` repeat, and both answer the
    // modelled 200 with the empty response the model declares.
    for attempt in 1..=2 {
        let (status, body) = omni
            .over_the_wire(
                "StopTelemetryQuerySession",
                STOP_TELEMETRY_QUERY_SESSION_INPUT_SCHEMA,
                &StopTelemetryQuerySessionInput {
                    session_id: started.session_id.clone(),
                },
            )
            .await;
        assert_eq!(
            status,
            200,
            "attempt {attempt}: StopTelemetryQuerySession over the wire answered {status}: {:?}",
            String::from_utf8_lossy(&body)
        );
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&body);
        StopTelemetryQuerySessionOutput::deserialize(&mut deserializer).unwrap_or_else(|error| {
            panic!("attempt {attempt}: the response does not deserialize: {error:?}")
        });
    }
}

/// The same id with its last character replaced by another the `sessionId` pattern
/// admits, so the result is a well-formed id the store holds nothing under.
fn flip_last_character(session_id: &str) -> String {
    let mut characters: Vec<char> = session_id.chars().collect();
    let last = characters
        .pop()
        .expect("a sessionId holds at least one character");
    characters.push(if last == 'z' { 'y' } else { 'z' });
    characters.into_iter().collect()
}

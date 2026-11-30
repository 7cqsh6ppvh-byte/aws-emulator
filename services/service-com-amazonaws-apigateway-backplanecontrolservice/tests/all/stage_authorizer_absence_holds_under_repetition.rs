// SPDX-License-Identifier: CC0-1.0

//! What a client that WATCHES a `CUSTOM`-authorized stage reads: the evidence one SEQUENCE of
//! requests leaves, and what LOOKING at that evidence does to it.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > The evidence a deployed stage leaves is a function of the REQUESTS it answered and of
//! > nothing else. Each answered request adds exactly ONE record to the destination its
//! > `accessLogSettings` name, and a run of the method's integration happens only where the
//! > policy the method's `CUSTOM` authorizer returned admitted that call — so over ANY sequence
//! > of requests the destination holds one record per answered request and the backing
//! > function's own log group holds one run per admitted request, whatever the sequence's order
//! > and however many refusals sit between two admitted calls. READING either group is not one
//! > of those events: a client that looks again is answered exactly what it was answered
//! > before, and a look at the backing function's group before anything ran neither brings that
//! > group into being nor runs the integration.
//!
//! Why the rule needs the repetition and the second look: a client proving "the refused request
//! did not reach the backend" does not read once — it watches, looking at the function's own
//! group over a window while requests keep arriving, and it believes the absence only if the
//! absence is still there on the next look. Under that reading two defects an answered-once
//! assertion cannot see become visible: evidence that GROWS while nothing but a read happens (a
//! read that dispatches the integration, materialises the group or re-delivers a record), and an
//! absence that holds only until some later request of the sequence leaks a run of the backend
//! into it. `Authorizer$authorizerResultTtlInSeconds` "if it equals 0, authorization caching is
//! disabled", so every request of the sequence reaches the function on its own and no row is
//! decided by the row before it.
//!
//! The rows differ along what the rule generalises over: WHAT the authorizer's function returned
//! for the presented token (an `Allow` naming the invoked method, an explicit `Deny`, an `Allow`
//! naming another method), whether the identity source is carried at all, WHERE in the sequence
//! the request sits — refusals before any admitted call, where the function's group does not
//! exist at all; refusals after one, where it exists and holds another request's line; and
//! admitted calls interleaved between them — and HOW the request addresses the stage.
//!
//! What the neighbouring suites pin, and this one does not repeat:
//! [`crate::stage_authorizer_deny_blocks_the_backend`] pins the DECISIONS and the record's whole
//! rendering, [`crate::stage_authorizer_decision_on_the_served_wire`] pins the same answers as a
//! client reading a socket sees them, and
//! [`crate::stage_authorizer_evidence_is_complete_when_the_client_is_answered`] pins that one
//! answered request's evidence is readable with nothing awaited. None of them looks TWICE, and
//! none drives a sequence long enough for a leaked run or a re-delivered record to show. The
//! stage, the addressing and the reading of an answer are all that suite's
//! ([`deployed`], [`Row`], [`invoke`], [`backend_runs`]) rather than a copy of them, so none of
//! the four can disagree about the wiring or about what one answer says.
//!
//! Only a cross-service suite can pin this: the api, the authorizer record, the stage and its
//! logging configuration are API Gateway's, both functions are AWS Lambda's, and the groups every
//! piece of evidence is read from are CloudWatch Logs' — all three on ONE engine, as
//! `core/router/src/lib.rs` mounts them.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::stage_authorizer_deny_blocks_the_backend::{
    delivered, deployed, emulator, ACCESS_GROUP, BACKEND_FUNCTION, BACKEND_MARKER, EXPLICIT_DENY,
    NOT_AUTHORIZED, RESOURCE_PATH, STAGE, UNAUTHORIZED_MESSAGE,
};
use crate::stage_authorizer_evidence_is_complete_when_the_client_is_answered::{
    backend_runs, invoke, Addressing, Row,
};

/// The sequence the rule is asserted over, in the order it is driven: refusals of all three
/// classes before anything has ever run, an admitted call, more refusals once the function's
/// group exists and holds that call's line, and a second admitted call after them.
const SEQUENCE: &[Row] = &[
    Row {
        case: "an explicit deny, before anything of the backend has ever run",
        token: Some("deny-me"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(EXPLICIT_DENY),
        backend_runs: false,
    },
    Row {
        case: "nothing at the identity source, still before any run",
        token: None,
        addressing: Addressing::InvokeHost,
        status: 401,
        message: Some(UNAUTHORIZED_MESSAGE),
        backend_runs: false,
    },
    Row {
        case: "a policy allowing another method, still before any run",
        token: Some("other-method"),
        addressing: Addressing::EndpointInThePath,
        status: 403,
        message: Some(NOT_AUTHORIZED),
        backend_runs: false,
    },
    Row {
        case: "a second explicit deny, so a refusal repeated leaks no run",
        token: Some("deny-me"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(EXPLICIT_DENY),
        backend_runs: false,
    },
    Row {
        case: "the admitted call that brings the function's group into being",
        token: Some("allow-me"),
        addressing: Addressing::InvokeHost,
        status: 200,
        message: None,
        backend_runs: true,
    },
    Row {
        case: "an explicit deny once the group exists and holds another request's line",
        token: Some("deny-me"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(EXPLICIT_DENY),
        backend_runs: false,
    },
    Row {
        case: "nothing at the identity source, after a run",
        token: None,
        addressing: Addressing::EndpointInThePath,
        status: 401,
        message: Some(UNAUTHORIZED_MESSAGE),
        backend_runs: false,
    },
    Row {
        case: "a policy allowing another method, after a run",
        token: Some("other-method"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(NOT_AUTHORIZED),
        backend_runs: false,
    },
    Row {
        case: "a second admitted call, which adds exactly one more run",
        token: Some("allow-me"),
        addressing: Addressing::EndpointInThePath,
        status: 200,
        message: None,
        backend_runs: true,
    },
    Row {
        case: "a last explicit deny, after two runs",
        token: Some("deny-me"),
        addressing: Addressing::InvokeHost,
        status: 403,
        message: Some(EXPLICIT_DENY),
        backend_runs: false,
    },
];

/// What a client reads of `group` twice in a row, which has to be the same reading both times: a
/// read is not an event the group records. `None` is the answer for a group the account holds none
/// of at all — what "nothing ran and nothing was created" looks like to a client — and it has to
/// stay `None` for a second look too.
async fn looked_at_twice(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
) -> Option<Vec<String>> {
    let first = delivered(router, group).await;
    let again = delivered(router, group).await;
    assert_eq!(
        again, first,
        "case {case:?}: expected a second look at {group:?} to read exactly what the first read, \
         got {again:?} after {first:?}"
    );
    first
}

/// RULE: over a sequence of requests the stage's destination holds one record per answered
/// request and the backing function's group one run per admitted request — and looking at either
/// group changes neither.
#[tokio::test]
async fn the_evidence_of_a_sequence_of_requests_is_the_sequence_and_not_the_looking() {
    let mut router = emulator();
    let api = deployed(&router).await;
    let backend_group = format!("/aws/lambda/{BACKEND_FUNCTION}");

    // Before anything is asked of the stage: the backing function has left nothing behind, and
    // looking for it does not bring its group into being. So every absence below is this run's
    // own doing rather than a reading that was always true.
    let before = looked_at_twice(&router, "before any request", &backend_group).await;
    assert!(
        backend_runs(&before.clone().unwrap_or_default()).is_empty(),
        "before any request: expected no run of the backend in {backend_group:?}, got {before:?}"
    );

    let mut answered = 0_usize;
    let mut admitted = 0_usize;
    for (index, row) in SEQUENCE.iter().enumerate() {
        let case = row.case;
        let marker = format!("marker-{index}");

        // The invoke is answered on a router that VERIFIES request signatures, as the emulator
        // does when it is started with request authentication on; this suite's own reads carry no
        // real signature, so verification goes back off for them.
        router.set_request_authentication(true);
        let answer = invoke(&router, &api, &marker, row).await;
        router.set_request_authentication(false);
        answered += 1;
        if row.backend_runs {
            admitted += 1;
        }

        assert_eq!(
            answer.status,
            row.status,
            "case {case:?}: expected HTTP {} from the stage, got {} with {:?}",
            row.status,
            answer.status,
            answer.text()
        );
        match row.message {
            Some(sentence) => assert_eq!(
                answer.message(),
                sentence,
                "case {case:?}: expected the refusal {sentence:?}, got {:?}",
                answer.text()
            ),
            None => assert_eq!(
                answer.json(),
                json!({ "ran": marker }),
                "case {case:?}: expected the integration's own answer for {marker:?}, got {:?}",
                answer.text()
            ),
        }
        let request_id = answer
            .request_id
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the answer reported no request id"));

        // The destination has gained exactly one record — this request's — and reading it leaves
        // it as it was.
        let records = looked_at_twice(&router, case, ACCESS_GROUP)
            .await
            .unwrap_or_default();
        assert_eq!(
            records.len(),
            answered,
            "case {case:?}: expected {ACCESS_GROUP:?} to hold {answered} record(s) after \
             {answered} answered request(s), got {records:?}"
        );
        let mine: Vec<&String> = records
            .iter()
            .filter(|message| message.contains(&request_id))
            .collect();
        assert_eq!(
            mine.len(),
            1,
            "case {case:?}: expected exactly one record of the request {request_id:?} in \
             {ACCESS_GROUP:?}, got {records:?}"
        );
        let logged: Value = serde_json::from_str(mine[0]).unwrap_or(Value::Null);
        assert_eq!(
            logged
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            row.status.to_string(),
            "case {case:?}: expected the record to carry the answered status, got {:?}",
            mine[0]
        );
        assert_eq!(
            logged
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            format!("/{STAGE}/{RESOURCE_PATH}"),
            "case {case:?}: expected the record to carry the stage-qualified path, got {:?}",
            mine[0]
        );

        // And the backing function's own group holds one run per ADMITTED request and nothing
        // else: a refused request leaves no run of its own, whether or not the group already
        // holds another request's line, and reading the group adds none either.
        let held = looked_at_twice(&router, case, &backend_group)
            .await
            .unwrap_or_default();
        let runs = backend_runs(&held);
        assert_eq!(
            runs.len(),
            admitted,
            "case {case:?}: expected {admitted} run(s) of the backend in {backend_group:?} after \
             {admitted} admitted request(s), got {held:?}"
        );
        let wanted = format!("{BACKEND_MARKER} {marker}");
        let ran = runs.iter().any(|message| message.contains(&wanted));
        assert_eq!(
            ran, row.backend_runs,
            "case {case:?}: expected the backend to have run={} for {marker:?}, got the group \
             {backend_group:?} holding {held:?}",
            row.backend_runs
        );
    }
}

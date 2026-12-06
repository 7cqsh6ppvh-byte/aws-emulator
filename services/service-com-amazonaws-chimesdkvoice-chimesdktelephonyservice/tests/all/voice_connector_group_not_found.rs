// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the SENTENCE a Voice Connector GROUP operation is refused with
//! when the group id in its URI label names no stored group.
//!
//! The rule pinned here: this service words a not-found refusal per OPERATION, not once for
//! the resource. The three operations that resolve a group id — the read, the update and the
//! delete — agree on the status (404), the error class (`NotFoundException`, the shape each
//! one's model declares with `@httpError 404`) and the `Code` (`NotFound`, a value of the
//! model's `ErrorCode` enum), so the `Message` is the only part of the answer that tells a
//! client WHICH call failed: the read names the id by the input member's own words and quotes
//! it, the update appends it bare, and the delete labels it `ID` in upper case and quotes it.
//!
//! The table spans the id forms the modelled `VoiceConnectorGroupId` admits (`NonEmptyString`,
//! pattern `\S`, `smithy_query(query="operation", operation="GetVoiceConnectorGroup")`): the
//! two lengths of the ids this emulator mints, a UUID, a dashed word, a digits-only id and a
//! single character — and, in the last case below, an id the EMULATOR minted and a delete then
//! removed, so no row is the shape of one recorded request. The update's body varies across
//! the rows too (an empty routing list, a list naming a connector, with and without a call
//! distribution type), because the sentence is the id's and not the body's.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared engine,
//! the service, and the router dispatching signed restJson1 requests to it, so routing,
//! deserialization, the modelled constraints, the handler and the response envelope are all
//! exercised.

use serde_json::{json, Value};

use crate::voice_connector_lifecycle::{call, emulator, Reply};

/// The class every one of the three refusals is answered under: the shape each operation's
/// model declares for a lookup failure (`smithy_query(query="operation",
/// operation="GetVoiceConnectorGroup")` and its update and delete counterparts list
/// `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// The `Code` member each of them carries: the `NotFound` value of the model's `ErrorCode`
/// enum (`smithy_query(query="shape", shape="ErrorCode")`).
const NOT_FOUND_CODE: &str = "NotFound";

/// The sentence the group READ states for an id that resolves to nothing.
fn expected_read_message(voice_connector_group_id: &str) -> String {
    format!(
        "Could not find VoiceConnectorGroup for voice connector group id \
         '{voice_connector_group_id}'"
    )
}

/// The sentence the group UPDATE states for the same miss: its own wording, which carries the
/// id bare.
fn expected_update_message(voice_connector_group_id: &str) -> String {
    format!("Could not find VoiceConnectorGroup for {voice_connector_group_id}")
}

/// The sentence the group DELETE states for the same miss: its own wording, with the id
/// labelled in upper case and quoted.
fn expected_delete_message(voice_connector_group_id: &str) -> String {
    format!("Could not find VoiceConnectorGroup for ID '{voice_connector_group_id}'")
}

/// The three calls that resolve a group id, each with the sentence worded for it:
/// `(case, method, path, body, the sentence)`. `update_body` is what the update carries, so a
/// row can vary it without varying the expected answer.
fn group_calls(
    voice_connector_group_id: &str,
    update_body: Value,
) -> Vec<(&'static str, &'static str, String, Option<Value>, String)> {
    let path = format!("/voice-connector-groups/{voice_connector_group_id}");
    vec![
        (
            "the group read",
            "GET",
            path.clone(),
            None,
            expected_read_message(voice_connector_group_id),
        ),
        (
            "the group update",
            "PUT",
            path.clone(),
            Some(update_body),
            expected_update_message(voice_connector_group_id),
        ),
        (
            "the group delete",
            "DELETE",
            path,
            None,
            expected_delete_message(voice_connector_group_id),
        ),
    ]
}

/// The bodies the update rows carry, cycled through the id forms below: the required members
/// with an empty routing list, a list naming one connector, and a list plus the optional call
/// distribution type (`smithy_query(query="operation",
/// operation="UpdateVoiceConnectorGroup")`).
fn update_bodies() -> Vec<Value> {
    vec![
        json!({ "Name": "group-miss-probe", "VoiceConnectorItems": [] }),
        json!({
            "Name": "group-miss-probe-2",
            "VoiceConnectorItems": [
                { "VoiceConnectorId": "abcdefghijklmnopqrstu", "Priority": 1 },
            ],
        }),
        json!({
            "Name": "group.miss_probe-3",
            "VoiceConnectorItems": [],
            "CallDistributionType": "LoadBalancedDistribution",
        }),
    ]
}

/// The `Message` member of a refusal, or a panic naming the case.
fn message_of(reply: &Reply, case: &str) -> String {
    reply.json(case)["Message"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a Message member, got {}",
                reply.json(case)
            )
        })
        .to_string()
}

/// Id forms a group id can take, as `(case, id)`. The member is `NonEmptyString` with pattern
/// `\S` (`smithy_query(query="operation", operation="GetVoiceConnectorGroup")`), so any
/// non-blank string is well formed; these span the lengths this emulator mints, the UUID form,
/// a dashed word, a digits-only id and the shortest id the pattern admits.
const ABSENT_IDS: [(&str, &str); 6] = [
    ("the 21-character minted form", "abcdefghijklmnopqrstu"),
    ("the 22-character minted form", "k2m4p6r8t0v2x4z6b8d0f2"),
    ("the uuid form", "0f1e2d3c-4b5a-6978-8765-43210fedcba9"),
    ("a dashed word", "a-group-id-nothing-holds"),
    ("a digits-only id", "123456789012345678901"),
    ("the shortest id the pattern admits", "x"),
];

/// Each of the three group operations refuses an id nothing holds with ITS OWN sentence, the
/// requested id its only variable part — over every id form, and with the status, the class
/// and the `Code` the model declares.
#[tokio::test]
async fn each_group_operation_states_its_own_not_found_sentence() {
    let router = emulator();
    let bodies = update_bodies();

    for (index, (id_case, id)) in ABSENT_IDS.iter().enumerate() {
        let body = bodies[index % bodies.len()].clone();
        for (call_case, method, path, request_body, expected) in group_calls(id, body) {
            let case = format!("{call_case} with {id_case}");
            let reply = call(&router, method, &path, request_body.clone()).await;
            assert_eq!(
                reply.status,
                404,
                "case {case:?}: expected HTTP 404, got {} with body {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let class = reply.error_code(&case);
            assert_eq!(
                class, NOT_FOUND_CLASS,
                "case {case:?}: expected the {NOT_FOUND_CLASS} class, got {class:?}"
            );
            assert_eq!(
                reply.error_type.as_deref(),
                Some(NOT_FOUND_CLASS),
                "case {case:?}: expected x-amzn-errortype {NOT_FOUND_CLASS}, got {:?}",
                reply.error_type
            );
            let code = reply.json(&case)["Code"].clone();
            assert_eq!(
                code,
                json!(NOT_FOUND_CODE),
                "case {case:?}: expected the {NOT_FOUND_CODE} code, got {code}"
            );
            let message = message_of(&reply, &case);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );

            // A refused call writes nothing, so asking again states the same sentence.
            let again = call(&router, method, &path, request_body).await;
            let repeated = message_of(&again, &case);
            assert_eq!(
                repeated, message,
                "case {case:?}: expected a second call to state {message:?}, got {repeated:?}"
            );
        }
    }
}

/// The sentence belongs to the OPERATION: for one id, the read, the update and the delete
/// state three sentences that differ from one another, so no two of these calls are reported
/// alike.
#[tokio::test]
async fn the_three_group_operations_state_different_sentences() {
    let router = emulator();
    let bodies = update_bodies();

    for (index, (id_case, id)) in ABSENT_IDS.iter().enumerate() {
        let body = bodies[index % bodies.len()].clone();
        let mut stated: Vec<String> = Vec::new();
        for (call_case, method, path, request_body, _) in group_calls(id, body) {
            let case = format!("{call_case} with {id_case}");
            let reply = call(&router, method, &path, request_body).await;
            assert_eq!(
                reply.status, 404,
                "case {case:?}: expected HTTP 404, got {}",
                reply.status
            );
            let message = message_of(&reply, &case);
            assert!(
                !stated.contains(&message),
                "case {case:?}: expected a sentence of its own, got {message:?}, already stated \
                 by another operation"
            );
            stated.push(message);
        }
    }
}

/// The sentences are stated for a MISS only: a group the store holds is read, updated and
/// deleted rather than refused, and the id the EMULATOR minted for it then states each
/// operation's own sentence once the delete has removed it.
#[tokio::test]
async fn a_stored_group_is_served_rather_than_refused() {
    let router = emulator();
    let case = "a stored group, then the same id after its delete";

    let created = call(
        &router,
        "POST",
        "/voice-connector-groups",
        Some(json!({ "Name": "group-miss-subject", "VoiceConnectorItems": [] })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected the create to answer HTTP 201, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let id = created.json(case)["VoiceConnectorGroup"]["VoiceConnectorGroupId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a minted VoiceConnectorGroupId, got {}",
                created.json(case)
            )
        })
        .to_string();
    let path = format!("/voice-connector-groups/{id}");

    let read = call(&router, "GET", &path, None).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: expected HTTP 200 from the read of a stored group, got {} with body {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    let updated = call(
        &router,
        "PUT",
        &path,
        Some(json!({ "Name": "group-miss-subject-renamed", "VoiceConnectorItems": [] })),
    )
    .await;
    assert_eq!(
        updated.status,
        202,
        "case {case:?}: expected HTTP 202 from the update of a stored group, got {} with body {:?}",
        updated.status,
        String::from_utf8_lossy(&updated.body)
    );
    let deleted = call(&router, "DELETE", &path, None).await;
    assert_eq!(
        deleted.status,
        204,
        "case {case:?}: expected HTTP 204 from the delete of a stored group, got {} with body {:?}",
        deleted.status,
        String::from_utf8_lossy(&deleted.body)
    );

    // The group is gone, so every one of the three calls states the sentence worded for it,
    // with an id this emulator minted rather than one written by hand.
    let body = json!({ "Name": "group-miss-subject-again", "VoiceConnectorItems": [] });
    for (call_case, method, call_path, request_body, expected) in group_calls(&id, body) {
        let after_delete = call(&router, method, &call_path, request_body).await;
        assert_eq!(
            after_delete.status,
            404,
            "case {case:?}: expected HTTP 404 from {call_case} after the delete, got {} with \
             body {:?}",
            after_delete.status,
            String::from_utf8_lossy(&after_delete.body)
        );
        let message = message_of(&after_delete, case);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {call_case} to state {expected:?}, got {message:?}"
        );
    }
}

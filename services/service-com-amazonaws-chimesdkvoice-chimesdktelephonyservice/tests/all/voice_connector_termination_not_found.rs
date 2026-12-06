// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the SENTENCE a read under a Voice Connector's termination path
//! is refused with when the connector id it addresses names no stored connector.
//!
//! The rule pinned here: this service words a not-found refusal for the RESOURCE PATH the
//! request addressed, and for the resource under it that it could not resolve. The read of a
//! connector's termination SETTINGS resolves two things — the connector and the configuration
//! held on it — so a connector id that resolves to nothing is refused with a sentence naming
//! both and quoting the id, while a STORED connector holding no configuration is refused with
//! a sentence naming the settings alone and carrying the id unquoted; the read of that
//! connector's termination CREDENTIALS states its own sentence, which names the connector
//! alone and carries the id unquoted; and the read of the connector ITSELF states a fourth.
//! Status (404) and error class (`NotFoundException`) are the model's and are the same for
//! every one of those paths, so the message is the only thing that tells a client which lookup
//! failed.
//!
//! The table spans the id forms the modelled `VoiceConnectorId` pattern admits (both lengths
//! of the short form, its digit-only and mixed spellings, and the UUID form in two
//! spellings), plus an id the EMULATOR minted and a delete then removed — so no row is the
//! shape of one recorded request.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared
//! engine, the service, and the router dispatching signed restJson1 requests to it.

use serde_json::json;

use crate::voice_connector_lifecycle::{call, emulator, Reply};

/// The class a lookup failure is answered under, for BOTH paths below: the shape the model
/// declares for it (`smithy_query(query="operation", operation="GetVoiceConnectorTermination")`
/// lists `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// The sentence the termination SETTINGS read states for an id that resolves to nothing: the
/// two resources the read had to resolve, and the id the request gave, quoted.
fn expected_termination_message(voice_connector_id: &str) -> String {
    format!("Could not find VoiceConnector or Termination for voiceConnector '{voice_connector_id}'")
}

/// The sentence the termination CREDENTIALS read states for the same miss: its own wording,
/// naming the connector it could not resolve with the id unquoted.
fn expected_credentials_message(voice_connector_id: &str) -> String {
    format!("Could not find VoiceConnector for {voice_connector_id}")
}

/// The sentence the termination SETTINGS read states when the connector IS stored and holds no
/// configuration: the settings alone are the miss, and the connector's id is unquoted.
fn expected_missing_settings_message(voice_connector_id: &str) -> String {
    format!("Could not find Termination for VoiceConnector {voice_connector_id}")
}

/// The two reads under a connector's termination path, each with the sentence worded for it:
/// `(case, the path under `/voice-connectors/{id}`, the sentence)`.
fn sub_resource_reads(voice_connector_id: &str) -> Vec<(&'static str, String, String)> {
    vec![
        (
            "the termination settings read",
            format!("/voice-connectors/{voice_connector_id}/termination"),
            expected_termination_message(voice_connector_id),
        ),
        (
            "the termination credentials read",
            format!("/voice-connectors/{voice_connector_id}/termination/credentials"),
            expected_credentials_message(voice_connector_id),
        ),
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

/// Every id form the modelled pattern admits, as `(case, id)`.
/// Source: `smithy_query(query="operation", operation="GetVoiceConnectorTermination")`, member
/// `VoiceConnectorId` — pattern
/// `^([a-z0-9]{21,22}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$`.
const ABSENT_IDS: [(&str, &str); 6] = [
    ("the 21-character short form", "abcdefghijklmnopqrstu"),
    ("the 22-character short form", "k2m4p6r8t0v2x4z6b8d0f2"),
    ("a digits-only short form", "123456789012345678901"),
    ("a letters-and-digits short form", "a1b2c3d4e5f6g7h8i9j0k1"),
    (
        "the uuid form",
        "0f1e2d3c-4b5a-6978-8765-43210fedcba9",
    ),
    (
        "the uuid form spelled in digits",
        "12345678-9012-3456-7890-123456789012",
    ),
];

/// Each read under a connector's termination path states the sentence worded for THAT path,
/// with the requested id as its only variable part — over every id form the model admits.
#[tokio::test]
async fn each_sub_resource_read_states_its_own_not_found_sentence() {
    let router = emulator();

    for (id_case, id) in ABSENT_IDS {
        for (read_case, path, expected) in sub_resource_reads(id) {
            let case = format!("{read_case} with {id_case}");
            let reply = call(&router, "GET", &path, None).await;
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
            let message = message_of(&reply, &case);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );

            // A refusal reports; asking twice states the same sentence, so nothing about the
            // first read changed what the second one sees.
            let again = call(&router, "GET", &path, None).await;
            let repeated = message_of(&again, &case);
            assert_eq!(
                repeated, message,
                "case {case:?}: expected a second read to state {message:?}, got {repeated:?}"
            );
        }
    }
}

/// The sentence belongs to the PATH: for the one id, each read under the connector's
/// termination path and the read of the connector itself state sentences that differ from one
/// another, so no two of these lookups are reported alike.
#[tokio::test]
async fn the_sub_resource_reads_and_the_connector_read_state_different_sentences() {
    let router = emulator();

    for (id_case, id) in ABSENT_IDS {
        let connector = call(&router, "GET", &format!("/voice-connectors/{id}"), None).await;
        assert_eq!(
            connector.status, 404,
            "case {id_case:?}: expected HTTP 404 from the connector read, got {}",
            connector.status
        );
        let connector_message = message_of(&connector, id_case);

        let mut stated: Vec<String> = vec![connector_message.clone()];
        for (read_case, path, _) in sub_resource_reads(id) {
            let case = format!("{read_case} with {id_case}");
            let reply = call(&router, "GET", &path, None).await;
            assert_eq!(
                reply.status, 404,
                "case {case:?}: expected HTTP 404, got {}",
                reply.status
            );
            let message = message_of(&reply, &case);
            assert!(
                !stated.contains(&message),
                "case {case:?}: expected a sentence of its own, got {message:?}, already stated \
                 by another path"
            );
            stated.push(message);
        }
    }
}

/// The sentence is stated for a MISS only: a connector the store holds is read 200 on each
/// sub-resource path that HOLDS something — and the settings path, whose resource is the
/// configuration itself, states the sentence for a missing configuration until a write stores
/// one. Once a delete has removed the connector, the same id states each path's own
/// connector-miss sentence.
#[tokio::test]
async fn a_stored_connector_is_read_rather_than_refused() {
    let router = emulator();
    let case = "a stored connector, then the same id after its delete";

    let created = call(
        &router,
        "POST",
        "/voice-connectors",
        Some(json!({ "Name": "termination-miss-connector", "RequireEncryption": true })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected the create to answer HTTP 201, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let id = created.json(case)["VoiceConnector"]["VoiceConnectorId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a minted VoiceConnectorId, got {}",
                created.json(case)
            )
        })
        .to_string();
    let path = format!("/voice-connectors/{id}/termination");

    // Nothing written yet: the connector resolves, so the credentials read is a 200 report of
    // "none" — a connector holds a credential SET, empty until a write fills it. The settings
    // read addresses the configuration itself, which does not exist yet, so it is the miss
    // worded for a stored connector holding none.
    let unwritten_settings = call(&router, "GET", &path, None).await;
    assert_eq!(
        unwritten_settings.status,
        404,
        "case {case:?}: expected HTTP 404 from the settings read of a connector holding none, \
         got {} with body {:?}",
        unwritten_settings.status,
        String::from_utf8_lossy(&unwritten_settings.body)
    );
    let unwritten_message = message_of(&unwritten_settings, case);
    assert_eq!(
        unwritten_message,
        expected_missing_settings_message(&id),
        "case {case:?}: expected the missing-settings sentence {:?}, got {unwritten_message:?}",
        expected_missing_settings_message(&id)
    );
    let unwritten_credentials = call(
        &router,
        "GET",
        &format!("/voice-connectors/{id}/termination/credentials"),
        None,
    )
    .await;
    assert_eq!(
        unwritten_credentials.status,
        200,
        "case {case:?}: expected HTTP 200 from the credentials read of a connector holding \
         none, got {} with body {:?}",
        unwritten_credentials.status,
        String::from_utf8_lossy(&unwritten_credentials.body)
    );

    let written = call(
        &router,
        "PUT",
        &path,
        Some(json!({ "Termination": { "CallingRegions": ["US"] } })),
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "case {case:?}: expected the write to answer HTTP 200, got {} with body {:?}",
        written.status,
        String::from_utf8_lossy(&written.body)
    );
    let read = call(&router, "GET", &path, None).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: expected HTTP 200 for a connector holding settings, got {} with body {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );

    // The connector is gone, so neither read resolves it or anything under it — and each
    // states its own sentence with the id the EMULATOR minted, not one written by hand.
    let deleted = call(&router, "DELETE", &format!("/voice-connectors/{id}"), None).await;
    assert_eq!(
        deleted.status,
        204,
        "case {case:?}: expected the delete to answer HTTP 204, got {} with body {:?}",
        deleted.status,
        String::from_utf8_lossy(&deleted.body)
    );
    for (read_case, read_path, expected) in sub_resource_reads(&id) {
        let after_delete = call(&router, "GET", &read_path, None).await;
        assert_eq!(
            after_delete.status,
            404,
            "case {case:?}: expected HTTP 404 from {read_case} after the delete, got {} with \
             body {:?}",
            after_delete.status,
            String::from_utf8_lossy(&after_delete.body)
        );
        let message = message_of(&after_delete, case);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {read_case} to state {expected:?}, got {message:?}"
        );
    }
}

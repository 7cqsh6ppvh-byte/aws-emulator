// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the REMOVAL of a Voice Connector's termination settings — the
//! route under a connector's own path that takes the configuration the write beside it stored
//! away again.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so routing, deserialization, the modelled constraints, the handler and
//! the response envelope are all exercised, not just the handler body.
//!
//! The rules pinned here, each over a SET of inputs rather than one recorded request:
//!
//! 1. the delete takes the addressed connector's whole termination configuration away: it
//!    answers HTTP 204 with an empty body and the following read no longer resolves a
//!    configuration on that connector — walked over the member set and the value forms a
//!    stored configuration can take, since the configuration removed is the one the write
//!    stored;
//! 2. the connector is left in the state a connector nothing ever wrote settings for is in, so
//!    a delete of a connector holding no configuration is answered the same way, a second
//!    delete too, and a write after the delete starts from this service's defaults rather than
//!    from the configuration the delete removed;
//! 3. the delete reaches ONE sub-resource of ONE connector: the connector itself still reads
//!    back, the termination CREDENTIALS held beside the settings stay stored, and another
//!    connector's settings are untouched;
//! 4. a well-formed connector id that names no stored connector is refused with the class the
//!    model declares for a lookup failure and the sentence this service words for a request
//!    that writes under a connector's own path, and nothing is removed for it.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared engine,
//! the service, and the router dispatching signed restJson1 requests to it.

use serde_json::{json, Value};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::voice_connector_lifecycle::{call, emulator, Reply};

/// The error class a lookup failure is answered under: the shape the model declares for it
/// (`smithy_query(query="operation", operation="DeleteVoiceConnectorTermination")` lists
/// `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// The calls-per-second ceiling a configuration whose write named none carries.
/// Source: `smithy_query(query="shape", shape="Termination")`, member `CpsLimit` — "The limit
/// on calls per second. Max value based on account service quota. Default value of 1."
const DEFAULT_CPS_LIMIT: i64 = 1;

/// The termination path of one connector:
/// `/voice-connectors/{VoiceConnectorId}/termination`
/// (`smithy_query(query="operation", operation="DeleteVoiceConnectorTermination")`, `http.uri`).
fn termination_path(id: &str) -> String {
    format!("/voice-connectors/{id}/termination")
}

/// The termination CREDENTIALS path of one connector — the sub-resource beside the settings,
/// which this delete must leave alone
/// (`smithy_query(query="operation", operation="ListVoiceConnectorTerminationCredentials")`,
/// `http.uri`).
fn credentials_path(id: &str) -> String {
    format!("/voice-connectors/{id}/termination/credentials")
}

/// Create one Voice Connector and hand back its minted id.
async fn create_connector(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = call(
        router,
        "POST",
        "/voice-connectors",
        Some(json!({ "Name": name, "RequireEncryption": true })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected the connector create to answer HTTP 201, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    created.json(case)["VoiceConnector"]["VoiceConnectorId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a minted VoiceConnectorId, got {}",
                created.json(case)
            )
        })
        .to_string()
}

/// Write one `Termination` structure onto a connector, asserting the write was admitted.
async fn write_termination(router: &MultiServiceRouter, case: &str, id: &str, termination: &Value) {
    let written = call(
        router,
        "PUT",
        &termination_path(id),
        Some(json!({ "Termination": termination.clone() })),
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "case {case:?}: expected the termination write to answer HTTP 200, got {} with body {:?}",
        written.status,
        String::from_utf8_lossy(&written.body)
    );
}

/// Read a connector's termination settings, asserting the read was answered 200, and hand back
/// its body.
async fn read_termination(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let read = call(router, "GET", &termination_path(id), None).await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: expected the termination read to answer HTTP 200, got {} with body {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json(case)
}

/// Assert the addressed connector holds NO termination configuration: the read resolves the
/// connector and then finds no configuration on it, which is the 404 worded for that miss — the
/// settings alone, with the connector's id unquoted. `voice_connector_termination_not_found.rs`
/// is the suite that pins that sentence beside the other misses under this path.
async fn assert_no_termination(router: &MultiServiceRouter, case: &str, id: &str) {
    let read = call(router, "GET", &termination_path(id), None).await;
    assert_eq!(
        read.status,
        404,
        "case {case:?}: expected the termination read to answer HTTP 404 for a connector \
         holding no configuration, got {} with body {:?}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    let class = read.error_code(case);
    assert_eq!(
        class, NOT_FOUND_CLASS,
        "case {case:?}: expected the {NOT_FOUND_CLASS} class, got {class:?}"
    );
    let expected = format!("Could not find Termination for VoiceConnector {id}");
    let message = read.json(case)["Message"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a Message member, got {}",
                read.json(case)
            )
        })
        .to_string();
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

/// Delete a connector's termination settings, asserting the answer is the modelled 204 with an
/// empty body (`SUCCESS_STATUS` 204, output `smithy.api#Unit`).
async fn delete_termination(router: &MultiServiceRouter, case: &str, id: &str) -> Reply {
    let reply = call(router, "DELETE", &termination_path(id), None).await;
    assert_eq!(
        reply.status,
        204,
        "case {case:?}: expected the termination delete to answer HTTP 204, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert!(
        reply.body.is_empty(),
        "case {case:?}: expected an empty body on the 204, got {:?}",
        String::from_utf8_lossy(&reply.body)
    );
    reply
}

/// The configurations a delete is walked over: rows differ along which members the write named
/// and along the value forms each member takes — the dimensions a stored configuration
/// generalises over. `(case, the `Termination` structure the write carries)`
fn stored_configurations() -> Vec<(&'static str, Value)> {
    vec![
        (
            "every member named",
            json!({
                "CpsLimit": 10,
                "DefaultPhoneNumber": "+15551234567",
                "CallingRegions": ["US", "GB", "DE"],
                "CidrAllowedList": ["10.24.34.0/23"],
                "Disabled": false,
            }),
        ),
        ("only the calling regions", json!({ "CallingRegions": ["US"] })),
        ("no member at all", json!({})),
        (
            "termination switched off",
            json!({ "CallingRegions": ["US"], "Disabled": true }),
        ),
        (
            "a ceiling well above the published minimum",
            json!({ "CpsLimit": 1_000, "CallingRegions": ["JP", "BR", "US"] }),
        ),
        (
            "several allowed address blocks",
            json!({
                "CidrAllowedList": ["10.24.34.0/23", "192.0.2.0/24", "198.51.100.0/27"],
                "CallingRegions": ["US"],
            }),
        ),
        (
            "only an outbound calling number",
            json!({ "DefaultPhoneNumber": "+442071838750" }),
        ),
    ]
}

/// RULE 1: the delete takes the whole stored configuration away — whatever that configuration
/// was — and the following read reports the connector as holding no settings.
#[tokio::test]
async fn the_delete_takes_the_stored_configuration_away() {
    let router = emulator();

    for (case, termination) in stored_configurations() {
        let id = create_connector(&router, case, "deleted-termination-connector").await;
        write_termination(&router, case, &id, &termination).await;

        // The configuration is there to be removed: the read before the delete reports it.
        let before = read_termination(&router, case, &id).await;
        assert!(
            before["Termination"].is_object(),
            "case {case:?}: expected the written configuration to be reported before the \
             delete, got {before}"
        );

        delete_termination(&router, case, &id).await;

        assert_no_termination(&router, case, &id).await;

        // A read reports; reading again cannot bring back what the delete removed.
        assert_no_termination(&router, &format!("{case}, read again"), &id).await;
    }
}

/// RULE 2: the delete leaves the connector in the state a connector nothing ever wrote settings
/// for is in — so a connector holding no configuration is answered the same way, a second
/// delete too, and nothing a read sees differs between the two.
#[tokio::test]
async fn a_connector_holding_no_configuration_is_answered_the_same_way() {
    let router = emulator();
    // (case, the configuration written before the delete, if any)
    let rows: Vec<(&str, Option<Value>)> = vec![
        ("a connector nothing ever wrote settings for", None),
        (
            "a connector whose settings were written and removed",
            Some(json!({ "CpsLimit": 25, "CallingRegions": ["US"] })),
        ),
        (
            "a connector whose bare settings were written and removed",
            Some(json!({})),
        ),
    ];

    for (case, written) in rows {
        let id = create_connector(&router, case, "repeatedly-deleted-connector").await;
        if let Some(termination) = &written {
            write_termination(&router, case, &id, termination).await;
        }

        // Three deletes in a row: the first removes whatever was stored, and each one after it
        // finds the connector already in the asked-for state, which is not a refusal.
        for round in 1..=3 {
            let round_case = format!("{case}, delete {round}");
            delete_termination(&router, &round_case, &id).await;
            assert_no_termination(&router, &round_case, &id).await;
        }
    }
}

/// RULE 2, the re-write half: a write after the delete starts from this service's defaults, so a
/// member the removed configuration carried and the new write does not is at its default rather
/// than back at the removed value.
#[tokio::test]
async fn a_write_after_the_delete_starts_from_the_services_defaults() {
    let router = emulator();
    // (case, the configuration removed, the configuration written after it, the expected report)
    let rows: Vec<(&str, Value, Value, Value)> = vec![
        (
            "a full configuration removed, a bare one written",
            json!({
                "CpsLimit": 40,
                "DefaultPhoneNumber": "+15551234567",
                "CallingRegions": ["US", "CA"],
                "CidrAllowedList": ["10.24.34.0/23"],
                "Disabled": true,
            }),
            json!({ "CallingRegions": ["GB"] }),
            json!({
                "CpsLimit": DEFAULT_CPS_LIMIT,
                "CallingRegions": ["GB"],
                "CidrAllowedList": [],
                "Disabled": false,
            }),
        ),
        (
            "a full configuration removed, an empty one written",
            json!({
                "CpsLimit": 7,
                "DefaultPhoneNumber": "+493012345678",
                "CallingRegions": ["DE", "FR"],
                "CidrAllowedList": ["192.0.2.0/24"],
                "Disabled": true,
            }),
            json!({}),
            json!({
                "CpsLimit": DEFAULT_CPS_LIMIT,
                "CallingRegions": [],
                "CidrAllowedList": [],
                "Disabled": false,
            }),
        ),
        (
            "a bare configuration removed, a full one written",
            json!({ "CallingRegions": ["US"] }),
            json!({
                "CpsLimit": 12,
                "DefaultPhoneNumber": "+15550100",
                "CallingRegions": ["US", "MX"],
                "CidrAllowedList": ["198.51.100.0/27"],
                "Disabled": true,
            }),
            json!({
                "CpsLimit": 12,
                "DefaultPhoneNumber": "+15550100",
                "CallingRegions": ["US", "MX"],
                "CidrAllowedList": ["198.51.100.0/27"],
                "Disabled": true,
            }),
        ),
    ];

    for (case, removed, rewritten, expected) in rows {
        let id = create_connector(&router, case, "rewritten-after-delete").await;
        write_termination(&router, case, &id, &removed).await;
        delete_termination(&router, case, &id).await;
        write_termination(&router, case, &id, &rewritten).await;

        let reported = read_termination(&router, case, &id).await;
        assert_eq!(
            reported["Termination"], expected,
            "case {case:?}: expected the read to report {expected}, got {}",
            reported["Termination"]
        );
    }
}

/// RULE 3: the delete reaches ONE sub-resource of ONE connector — the connector still reads
/// back, the termination credentials held beside the settings stay stored, and another
/// connector's settings are untouched.
#[tokio::test]
async fn the_delete_reaches_only_the_addressed_connectors_settings() {
    let router = emulator();
    let case = "one sub-resource of one connector";

    let addressed = create_connector(&router, case, "addressed-connector").await;
    let other = create_connector(&router, case, "other-connector").await;

    let addressed_settings = json!({ "CpsLimit": 5, "CallingRegions": ["US"] });
    let other_settings = json!({ "CpsLimit": 50, "CallingRegions": ["GB", "IE"], "Disabled": true });
    write_termination(&router, case, &addressed, &addressed_settings).await;
    write_termination(&router, case, &other, &other_settings).await;

    // Credentials live under the same connector, on their own path. They are not what this
    // delete addresses.
    let usernames = json!(["sip-user-one", "sip-user-two"]);
    let credentials_written = call(
        &router,
        "POST",
        &format!("{}?operation=put", credentials_path(&addressed)),
        Some(json!({
            "Credentials": [
                { "Username": "sip-user-one", "Password": "Pass-One" },
                { "Username": "sip-user-two", "Password": "Pass-Two" },
            ]
        })),
    )
    .await;
    assert_eq!(
        credentials_written.status,
        204,
        "case {case:?}: expected the credentials write to answer HTTP 204, got {} with body {:?}",
        credentials_written.status,
        String::from_utf8_lossy(&credentials_written.body)
    );

    delete_termination(&router, case, &addressed).await;

    // The connector itself is still stored: the delete removed a configuration held on it, not
    // the resource it is held on.
    let connector = call(
        &router,
        "GET",
        &format!("/voice-connectors/{addressed}"),
        None,
    )
    .await;
    assert_eq!(
        connector.status,
        200,
        "case {case:?}: expected the connector to still read back HTTP 200, got {} with body {:?}",
        connector.status,
        String::from_utf8_lossy(&connector.body)
    );
    assert_eq!(
        connector.json(case)["VoiceConnector"]["VoiceConnectorId"],
        json!(addressed),
        "case {case:?}: expected the connector read to report the addressed id, got {}",
        connector.json(case)
    );

    // The credential set beside the settings is untouched.
    let listed = call(&router, "GET", &credentials_path(&addressed), None).await;
    assert_eq!(
        listed.status,
        200,
        "case {case:?}: expected the credentials list to answer HTTP 200, got {} with body {:?}",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    assert_eq!(
        listed.json(case)["Usernames"], usernames,
        "case {case:?}: expected the credentials to be untouched by the settings delete, got {}",
        listed.json(case)
    );

    // The other connector keeps its own configuration.
    let other_reported = read_termination(&router, case, &other).await;
    assert_eq!(
        other_reported["Termination"],
        json!({
            "CpsLimit": 50,
            "CallingRegions": ["GB", "IE"],
            "CidrAllowedList": [],
            "Disabled": true,
        }),
        "case {case:?}: expected the other connector's settings to be untouched, got {}",
        other_reported["Termination"]
    );

    // And the addressed connector holds none.
    assert_no_termination(&router, case, &addressed).await;
}

/// RULE 4: a well-formed connector id that names no stored connector is refused with the class
/// the model declares for a lookup failure and the sentence worded for a request that writes
/// under a connector's own path, and nothing is removed for it.
#[tokio::test]
async fn an_id_naming_no_connector_is_a_lookup_failure() {
    let router = emulator();
    // Every id form the modelled pattern admits. Source:
    // `smithy_query(query="operation", operation="DeleteVoiceConnectorTermination")`, member
    // `VoiceConnectorId` — pattern
    // `^([a-z0-9]{21,22}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$`.
    let absent_ids = [
        ("the 21-character short form", "abcdefghijklmnopqrstu"),
        ("the 22-character short form", "k2m4p6r8t0v2x4z6b8d0f2"),
        ("a digits-only short form", "123456789012345678901"),
        ("the uuid form", "0f1e2d3c-4b5a-6978-8765-43210fedcba9"),
        ("the uuid form spelled in digits", "12345678-9012-3456-7890-123456789012"),
    ];

    // A connector that DOES hold settings, so the refusals can be seen to remove nothing.
    let bystander_case = "a connector no refused delete addressed";
    let bystander = create_connector(&router, bystander_case, "bystander-connector").await;
    let bystander_settings = json!({ "CpsLimit": 9, "CallingRegions": ["US"] });
    write_termination(&router, bystander_case, &bystander, &bystander_settings).await;

    for (case, id) in absent_ids {
        let reply = call(&router, "DELETE", &termination_path(id), None).await;
        assert_eq!(
            reply.status,
            404,
            "case {case:?}: expected HTTP 404, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let class = reply.error_code(case);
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
        let expected = format!("Could not find VoiceConnector with Id '{id}'");
        let message = reply.json(case)["Message"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a Message member, got {}",
                    reply.json(case)
                )
            })
            .to_string();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal worded for this request, {expected:?}, got \
             {message:?}"
        );
    }

    // An id the EMULATOR minted and a connector delete then removed is the same miss, so no row
    // of this table is the shape of one written-by-hand id.
    let removed_case = "an id whose connector was deleted";
    let removed = create_connector(&router, removed_case, "removed-connector").await;
    write_termination(&router, removed_case, &removed, &json!({ "CpsLimit": 3 })).await;
    let connector_deleted = call(
        &router,
        "DELETE",
        &format!("/voice-connectors/{removed}"),
        None,
    )
    .await;
    assert_eq!(
        connector_deleted.status,
        204,
        "case {removed_case:?}: expected the connector delete to answer HTTP 204, got {}",
        connector_deleted.status
    );
    let after = call(&router, "DELETE", &termination_path(&removed), None).await;
    assert_eq!(
        after.status,
        404,
        "case {removed_case:?}: expected HTTP 404, got {} with body {:?}",
        after.status,
        String::from_utf8_lossy(&after.body)
    );
    let after_message = after.json(removed_case)["Message"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {removed_case:?}: expected a Message member, got {}",
                after.json(removed_case)
            )
        })
        .to_string();
    assert_eq!(
        after_message,
        format!("Could not find VoiceConnector with Id '{removed}'"),
        "case {removed_case:?}: expected the refusal to name the id the request gave, got \
         {after_message:?}"
    );

    // Nothing any refused delete carried reached the store: the bystander still holds the
    // configuration written for it.
    let bystander_reported = read_termination(&router, bystander_case, &bystander).await;
    assert_eq!(
        bystander_reported["Termination"],
        json!({
            "CpsLimit": 9,
            "CallingRegions": ["US"],
            "CidrAllowedList": [],
            "Disabled": false,
        }),
        "case {bystander_case:?}: expected the untouched connector to still hold its settings, \
         got {}",
        bystander_reported["Termination"]
    );
}

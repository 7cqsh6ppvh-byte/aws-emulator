// SPDX-License-Identifier: CC0-1.0

//! Deleting a Voice Connector GROUP, end to end over the wire.
//!
//! One rule, pinned over a SET of inputs rather than one request: a group is deleted only
//! once nothing is associated with it. A group that routes to no Voice Connector is removed
//! (204, empty body) and is gone from state afterwards; a group that still routes to any is
//! refused `BadRequestException` (400) naming the group, and is LEFT in state unchanged,
//! together with every connector it routes to; and a group id no record holds is the
//! not-found refusal (404).
//!
//! The rows differ along the dimensions the rule generalises over: how many items a group
//! holds (one, two, and the three the model documents as the per-group maximum), whether
//! those items carry priorities of their own, whether the connectors are shared with another
//! group, how a group with no items was created (the member absent, and the member present
//! but empty), and how an unknown id is spelled.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared
//! engine, the service, and the router dispatching signed restJson1 requests to it, so
//! routing, deserialization, the modelled constraints, the handler and the response envelope
//! are all exercised.

use serde_json::{json, Value};

use crate::voice_connector_lifecycle::{call, emulator, Reply};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

/// The error class a refusal of a rule this OPERATION enforces is answered under
/// (`smithy_query(query="operation", operation="DeleteVoiceConnectorGroup")` lists
/// `BadRequestException`, `@httpError 400`).
const BAD_REQUEST_CLASS: &str = "BadRequestException";

/// The error class a refusal that could not resolve the group is answered under
/// (the same query lists `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// The `Code` member of each of the two refusals: values of the model's `ErrorCode` enum
/// (`smithy_query(query="shape", shape="ErrorCode")`).
pub(crate) const BAD_REQUEST_CODE: &str = "BadRequest";
pub(crate) const NOT_FOUND_CODE: &str = "NotFound";

/// Every value `CallDistributionType` admits.
/// Source: `smithy_query(query="shape", shape="CallDistributionType")`.
pub(crate) const CALL_DISTRIBUTION_TYPES: [&str; 2] =
    ["PriorityWeightedDistribution", "LoadBalancedDistribution"];

/// Create `count` Voice Connectors and hand back their minted ids.
pub(crate) async fn seed_connectors(router: &MultiServiceRouter, count: usize) -> Vec<String> {
    let mut ids = Vec::new();
    for index in 0..count {
        let reply = call(
            router,
            "POST",
            "/voice-connectors",
            Some(json!({
                "Name": format!("seed-connector-{index}"),
                "RequireEncryption": true,
            })),
        )
        .await;
        assert_eq!(
            reply.status, 201,
            "seeding connector {index}: expected HTTP 201, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        ids.push(
            reply.json("seed connector")["VoiceConnector"]["VoiceConnectorId"]
                .as_str()
                .expect("a minted connector id")
                .to_string(),
        );
    }
    ids
}

/// Create one group from `body` and hand back its minted id and the group it reported.
pub(crate) async fn create_group(
    router: &MultiServiceRouter,
    case: &str,
    body: Value,
) -> (String, Value) {
    let reply = call(router, "POST", "/voice-connector-groups", Some(body)).await;
    assert_eq!(
        reply.status, 201,
        "case {case:?}: expected HTTP 201 from the create, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let group = reply.json(case)["VoiceConnectorGroup"].clone();
    let id = group["VoiceConnectorGroupId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the created group has no id: {group}"))
        .to_string();
    (id, group)
}

/// The group the service reports for `id`, or a panic naming the case.
pub(crate) async fn fetch_group(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let reply = call(
        router,
        "GET",
        &format!("/voice-connector-groups/{id}"),
        None,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected the group to still be readable, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply.json(case)["VoiceConnectorGroup"].clone()
}

/// Assert `reply` is the refusal a client sees for a group that still routes to connectors.
fn assert_still_associated(reply: &Reply, case: &str, group_id: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(
        reply.error_code(case),
        BAD_REQUEST_CLASS,
        "case {case:?}: expected the {BAD_REQUEST_CLASS} class, got {:?}",
        reply.error_code(case)
    );
    let body = reply.json(case);
    assert_eq!(
        body["Code"],
        json!(BAD_REQUEST_CODE),
        "case {case:?}: expected the {BAD_REQUEST_CODE} code, got {body}"
    );
    let expected =
        format!("Cannot delete VoiceConnectorGroup '{group_id}' with associated voice connectors.");
    assert_eq!(
        body["Message"],
        json!(expected),
        "case {case:?}: expected {expected:?}, got {body}"
    );
}

/// One row of the "still associated" table: a group body and a label.
fn associated_rows(connectors: &[String]) -> Vec<(String, Value)> {
    vec![
        (
            "one item, priority defaulted".to_string(),
            json!({
                "Name": "group-one-item",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[0] }],
            }),
        ),
        (
            "two items with stated priorities".to_string(),
            json!({
                "Name": "group-two-items",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[0],
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[0], "Priority": 1 },
                    { "VoiceConnectorId": connectors[1], "Priority": 2 },
                ],
            }),
        ),
        (
            "three items, the documented per-group maximum".to_string(),
            json!({
                "Name": "group-three-items",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[1],
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[0], "Priority": 3 },
                    { "VoiceConnectorId": connectors[1], "Priority": 2 },
                    { "VoiceConnectorId": connectors[2], "Priority": 1 },
                ],
            }),
        ),
        (
            "one item, a connector two groups share".to_string(),
            json!({
                "Name": "group-sharing-a-connector",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[2], "Priority": 99 }],
            }),
        ),
    ]
}

/// RULE (the refusal half): a group that still routes to Voice Connectors is not deleted —
/// the delete is refused 400 with the sentence naming the group, and the group and the
/// connectors it routes to are all left exactly as they were.
#[tokio::test]
async fn a_group_that_still_routes_to_connectors_is_not_deleted() {
    let router = emulator();
    let connectors = seed_connectors(&router, 3).await;

    for (case, body) in associated_rows(&connectors) {
        let (id, created) = create_group(&router, &case, body).await;

        let refused = call(
            &router,
            "DELETE",
            &format!("/voice-connector-groups/{id}"),
            None,
        )
        .await;
        assert_still_associated(&refused, &case, &id);

        // The refusal changed nothing: the group reads back identical to the create's
        // answer, and the connectors it routes to are all still there.
        assert_eq!(
            fetch_group(&router, &case, &id).await,
            created,
            "case {case:?}: the refused delete changed the stored group"
        );
        for connector in &connectors {
            let reply = call(
                &router,
                "GET",
                &format!("/voice-connectors/{connector}"),
                None,
            )
            .await;
            assert_eq!(
                reply.status, 200,
                "case {case:?}: connector {connector} should be untouched, got {} with body {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
        }

        // Asking twice answers the same refusal: the first answer consumed nothing.
        let again = call(
            &router,
            "DELETE",
            &format!("/voice-connector-groups/{id}"),
            None,
        )
        .await;
        assert_still_associated(&again, &format!("{case} (repeated)"), &id);
    }
}

/// RULE (the success half): a group that routes to no Voice Connector is deleted — 204 with
/// an empty body — and is gone from state, so a later read and a later delete of the same id
/// are both the not-found refusal, while the connectors the store holds are untouched.
#[tokio::test]
async fn a_group_with_no_items_is_deleted_and_stays_deleted() {
    let router = emulator();
    let connectors = seed_connectors(&router, 1).await;

    // The rows differ along how a group with no routing was created: the member absent, the
    // member present but empty, and a distribution type named or not.
    let rows: Vec<(String, Value)> = vec![
        (
            "no VoiceConnectorItems member at all".to_string(),
            json!({ "Name": "empty-group-absent-member" }),
        ),
        (
            "an empty VoiceConnectorItems list".to_string(),
            json!({ "Name": "empty-group-empty-list", "VoiceConnectorItems": [] }),
        ),
        (
            format!("an empty group with {}", CALL_DISTRIBUTION_TYPES[0]),
            json!({
                "Name": "empty-group-distributed",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[0],
                "VoiceConnectorItems": [],
            }),
        ),
    ];

    for (case, body) in rows {
        let (id, _created) = create_group(&router, &case, body).await;

        let deleted = call(
            &router,
            "DELETE",
            &format!("/voice-connector-groups/{id}"),
            None,
        )
        .await;
        assert_eq!(
            deleted.status, 204,
            "case {case:?}: expected HTTP 204, got {} with body {:?}",
            deleted.status,
            String::from_utf8_lossy(&deleted.body)
        );
        assert!(
            deleted.body.is_empty(),
            "case {case:?}: expected an empty body, got {:?}",
            String::from_utf8_lossy(&deleted.body)
        );

        // The write is in state, not just in the answer: the read is the not-found refusal.
        let read_back = call(
            &router,
            "GET",
            &format!("/voice-connector-groups/{id}"),
            None,
        )
        .await;
        assert_eq!(
            read_back.status, 404,
            "case {case:?}: expected the deleted group to be gone, got {} with body {:?}",
            read_back.status,
            String::from_utf8_lossy(&read_back.body)
        );

        // And a second delete of the same id is that same refusal, not a second success.
        let again = call(
            &router,
            "DELETE",
            &format!("/voice-connector-groups/{id}"),
            None,
        )
        .await;
        assert_eq!(
            again.status, 404,
            "case {case:?}: expected HTTP 404 for the repeated delete, got {} with body {:?}",
            again.status,
            String::from_utf8_lossy(&again.body)
        );
        assert_eq!(
            again.error_code(&case),
            NOT_FOUND_CLASS,
            "case {case:?}: expected the {NOT_FOUND_CLASS} class, got {:?}",
            again.error_code(&case)
        );
    }

    // Nothing else was swept up: the seeded connector is still readable.
    let connector = &connectors[0];
    let reply = call(
        &router,
        "GET",
        &format!("/voice-connectors/{connector}"),
        None,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "the seeded connector should be untouched, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
}

/// RULE (the lookup half): a well-formed group id no record holds is the not-found refusal —
/// 404, the not-found code and the sentence naming the group class and quoting the id — in
/// whatever form the id is spelled.
#[tokio::test]
async fn deleting_a_group_nothing_holds_is_not_found() {
    let router = emulator();
    // The rows differ along the id's FORM: the minted form, a uuid, one carrying punctuation
    // the `\S` pattern `VoiceConnectorGroupId` declares admits, and a single character.
    let ids = [
        "abcdef0123456789abcde",
        "0a1b2c3d-4e5f-6a7b-8c9d-0e1f2a3b4c5d",
        "a-group-id-nothing-holds",
        "x",
    ];

    for id in ids {
        let case = format!("DELETE /voice-connector-groups/{id}");
        let reply = call(
            &router,
            "DELETE",
            &format!("/voice-connector-groups/{id}"),
            None,
        )
        .await;
        assert_eq!(
            reply.status, 404,
            "case {case:?}: expected HTTP 404, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.error_code(&case),
            NOT_FOUND_CLASS,
            "case {case:?}: expected the {NOT_FOUND_CLASS} class, got {:?}",
            reply.error_code(&case)
        );
        let body = reply.json(&case);
        assert_eq!(
            body["Code"],
            json!(NOT_FOUND_CODE),
            "case {case:?}: expected the {NOT_FOUND_CODE} code, got {body}"
        );
        // The group DELETE's own sentence, which labels the id in upper case: the three group
        // operations word this refusal differently, and
        // `crate::voice_connector_group_not_found` pins all three.
        let expected = format!("Could not find VoiceConnectorGroup for ID '{id}'");
        assert_eq!(
            body["Message"],
            json!(expected),
            "case {case:?}: expected {expected:?}, got {body}"
        );
    }
}

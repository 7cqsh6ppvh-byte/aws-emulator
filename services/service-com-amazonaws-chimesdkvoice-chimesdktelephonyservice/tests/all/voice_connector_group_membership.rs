// SPDX-License-Identifier: CC0-1.0

//! What a Voice Connector GROUP's routing does to the connectors it names, end to end over
//! HTTP.
//!
//! The RULE pinned here: a Voice Connector a stored group still routes to is REFERENCED, and
//! a referenced resource is not destroyed on request — the delete is refused with the
//! modelled `BadRequestException` (HTTP 400) and writes nothing, so both the connector and
//! the group that holds the reference are still readable exactly as they were. Only once no
//! stored group routes to it does the same delete succeed, and the connector is then reported
//! as absent by every operation that resolves one.
//!
//! This is the CONNECTOR side of the reference. The group side — a group that still routes to
//! connectors refusing its own delete, and what an update writes into a group — is pinned by
//! the sibling suites `voice_connector_group_deletion` and
//! `voice_connector_group_routing_update`; the group update appears here only as the write
//! that CLEARS a reference.
//!
//! The tables span what the rule generalises over: how many connectors one group routes to
//! (one, two, the documented maximum of three), WHICH of them the delete names (first, middle,
//! last), the priorities the routing carries (both published bounds), and how many groups
//! reference one connector at once (one, two, three — cleared one at a time).
//!
//! The harness is the sibling suites': the emulator, the call and the answer of
//! `voice_connector_lifecycle`, and the group create/read and connector seeding of
//! `voice_connector_group_deletion`, so the crate keeps one helper per wire call.

use serde_json::{json, Value};
use service_com_amazonaws_chimesdkvoice_chimesdktelephonyservice::state::MAX_VOICE_CONNECTOR_ITEMS_PER_GROUP;
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::voice_connector_group_deletion::{
    create_group, fetch_group, seed_connectors, BAD_REQUEST_CODE,
};
use crate::voice_connector_lifecycle::{call, emulator, Reply};

/// The error class a refused delete of a still-referenced connector is answered under, as
/// the model declares it for a request the service's restrictions reject
/// (`smithy_query(query="operation", operation="DeleteVoiceConnector")`).
const REFERENCED_CLASS: &str = "BadRequestException";

/// The highest and the lowest priority a `VoiceConnectorItem` may carry.
/// Source: `smithy_query(query="shape", shape="VoiceConnectorItem")`, member `Priority`
/// (`@range(min: 1, max: 99)`, default 1).
const PRIORITY_BOUNDS: (i32, i32) = (1, 99);

/// The name `seed_connectors` gives the connector it created at `index`, which is what a
/// read of that connector must report back.
fn seeded_name(index: usize) -> String {
    format!("seed-connector-{index}")
}

/// The sentence a delete of a connector a group still routes to is refused with: fixed text
/// around the id the request named.
fn still_grouped_message(voice_connector_id: &str) -> String {
    format!("Could not delete VoiceConnector '{voice_connector_id}' with associated VoiceConnectorGroups")
}

/// The sentence an operation that resolves a connector id nothing holds answers with.
fn connector_not_found_message(voice_connector_id: &str) -> String {
    format!("Could not find VoiceConnector with Id '{voice_connector_id}'")
}

/// The `VoiceConnectorItems` body member for `items`.
fn items_body(items: &[(String, i32)]) -> Value {
    Value::Array(
        items
            .iter()
            .map(|(id, priority)| json!({ "VoiceConnectorId": id, "Priority": priority }))
            .collect(),
    )
}

/// Create a group routing to `items` and answer its minted id.
async fn routing_group(
    router: &MultiServiceRouter,
    name: &str,
    items: &[(String, i32)],
    case: &str,
) -> String {
    let (id, _) = create_group(
        router,
        case,
        json!({ "Name": name, "VoiceConnectorItems": items_body(items) }),
    )
    .await;
    id
}

/// Write `name` and `items` into a stored group — the call that CLEARS or narrows a
/// reference.
async fn write_group(
    router: &MultiServiceRouter,
    group_id: &str,
    name: &str,
    items: &[(String, i32)],
) -> Reply {
    call(
        router,
        "PUT",
        &format!("/voice-connector-groups/{group_id}"),
        Some(json!({ "Name": name, "VoiceConnectorItems": items_body(items) })),
    )
    .await
}

/// The `(VoiceConnectorId, Priority)` pairs a reported group routes to, in order.
fn reported_items(case: &str, group: &Value) -> Vec<(String, i64)> {
    group["VoiceConnectorItems"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no VoiceConnectorItems in {group}"))
        .iter()
        .map(|item| {
            (
                item["VoiceConnectorId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: item without an id: {item}"))
                    .to_string(),
                item["Priority"]
                    .as_i64()
                    .unwrap_or_else(|| panic!("case {case:?}: item without a priority: {item}")),
            )
        })
        .collect()
}

/// Delete a connector.
async fn delete_connector(router: &MultiServiceRouter, id: &str) -> Reply {
    call(router, "DELETE", &format!("/voice-connectors/{id}"), None).await
}

/// Read a connector back.
async fn read_connector(router: &MultiServiceRouter, id: &str) -> Reply {
    call(router, "GET", &format!("/voice-connectors/{id}"), None).await
}

/// Assert `reply` is the refusal a delete of a still-referenced connector gets, and that its
/// whole payload — class, code and sentence — states the connector the request named.
fn assert_refused(case: &str, reply: &Reply, voice_connector_id: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_eq!(
        reply.error_code(case),
        REFERENCED_CLASS,
        "case {case:?}: expected the {REFERENCED_CLASS} class, got {}",
        reply.error_code(case)
    );
    assert_eq!(
        reply.error_type.as_deref(),
        Some(REFERENCED_CLASS),
        "case {case:?}: expected x-amzn-errortype {REFERENCED_CLASS}, got {:?}",
        reply.error_type
    );
    let body = reply.json(case);
    assert_eq!(
        body["Code"],
        json!(BAD_REQUEST_CODE),
        "case {case:?}: expected Code {BAD_REQUEST_CODE:?}, got {}",
        body["Code"]
    );
    assert_eq!(
        body["Message"],
        json!(still_grouped_message(voice_connector_id)),
        "case {case:?}: expected the still-grouped sentence, got {}",
        body["Message"]
    );
}

/// RULE: a connector a stored group still routes to is not deleted — the request is refused
/// with the modelled bad request naming that connector, and neither the connector nor the
/// group that references it is written.
#[tokio::test]
async fn a_connector_a_group_still_routes_to_is_not_deleted() {
    // Rows: group size from one connector to the documented maximum, and every position in
    // the routing the deleted connector can occupy.
    for size in 1..=MAX_VOICE_CONNECTOR_ITEMS_PER_GROUP {
        for victim in 0..size {
            let label = format!("delete routed connector {victim} of a group of {size}");
            let router = emulator();

            let items: Vec<(String, i32)> = seed_connectors(&router, size)
                .await
                .into_iter()
                .enumerate()
                .map(|(index, id)| {
                    // Priorities walk the published range so the refusal is not keyed to one:
                    // the first item takes the floor, the last the ceiling, the one between
                    // them a value inside the range.
                    let priority = if index == 0 {
                        PRIORITY_BOUNDS.0
                    } else if index + 1 == size {
                        PRIORITY_BOUNDS.1
                    } else {
                        (PRIORITY_BOUNDS.0 + PRIORITY_BOUNDS.1) / 2
                    };
                    (id, priority)
                })
                .collect();
            let group_id = routing_group(&router, "routing-group", &items, &label).await;

            let doomed = items[victim].0.clone();
            let refused = delete_connector(&router, &doomed).await;
            assert_refused(&label, &refused, &doomed);

            // The connector survives the refusal, with the name it was created with.
            let fetched = read_connector(&router, &doomed).await;
            assert_eq!(
                fetched.status, 200,
                "case {label:?}: expected the connector to survive the refusal, got HTTP {}",
                fetched.status
            );
            assert_eq!(
                fetched.json(&label)["VoiceConnector"]["Name"],
                json!(seeded_name(victim)),
                "case {label:?}: expected the original Name, got {}",
                fetched.json(&label)["VoiceConnector"]["Name"]
            );

            // So does the group, routing to exactly what it was given.
            let still = fetch_group(&router, &label, &group_id).await;
            let expected: Vec<(String, i64)> = items
                .iter()
                .map(|(id, priority)| (id.clone(), i64::from(*priority)))
                .collect();
            assert_eq!(
                reported_items(&label, &still),
                expected,
                "case {label:?}: expected the group's routing unchanged"
            );

            // Every OTHER connector of the same group is just as protected.
            for (other, _) in items.iter().filter(|(id, _)| id != &doomed) {
                let also = delete_connector(&router, other).await;
                assert_refused(&format!("{label}, sibling {other}"), &also, other);
            }
        }
    }
}

/// RULE: a connector no stored group routes to is deleted — the reference, not the existence
/// of groups, is what refuses a delete.
#[tokio::test]
async fn a_connector_no_group_routes_to_is_deleted() {
    let router = emulator();
    let label = "unreferenced connector beside a group";
    // The first seeded connector is the one the group routes to; the other two are not in
    // any routing, one created before the group and one after it.
    let routed = seed_connectors(&router, 1).await.remove(0);
    let before = seed_connectors(&router, 1).await.remove(0);
    let group_id = routing_group(&router, "routing-group", &[(routed.clone(), 1)], label).await;
    let after = seed_connectors(&router, 1).await.remove(0);

    for (name, free) in [("created before the group", before), ("created after it", after)] {
        let case = format!("{label}: {name}");
        let deleted = delete_connector(&router, &free).await;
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
        let gone = read_connector(&router, &free).await;
        assert_eq!(
            gone.status, 404,
            "case {case:?}: expected the deleted connector to be absent, got HTTP {}",
            gone.status
        );
    }

    // The group and the connector it routes to are untouched by those deletes.
    let still = fetch_group(&router, label, &group_id).await;
    assert_eq!(
        reported_items(label, &still),
        vec![(routed, 1_i64)],
        "case {label:?}: expected the group's routing unchanged"
    );
}

/// RULE: clearing the reference is what makes the same delete succeed — while ANY stored
/// group still routes to the connector it stays refused, and once none does the delete
/// answers 204 and every later read reports the connector as absent.
#[tokio::test]
async fn clearing_every_reference_lets_the_same_delete_succeed() {
    // Rows: the number of groups routing to one connector, cleared one at a time.
    for group_count in 1..=3_usize {
        let label = format!("connector routed to by {group_count} group(s)");
        let router = emulator();

        let seeded = seed_connectors(&router, 2).await;
        let (shared, spare) = (seeded[0].clone(), seeded[1].clone());
        let mut group_ids = Vec::new();
        for n in 0..group_count {
            group_ids.push(
                routing_group(
                    &router,
                    &format!("group-{n}"),
                    &[(shared.clone(), 1), (spare.clone(), 2)],
                    &label,
                )
                .await,
            );
        }

        for (cleared, group_id) in group_ids.iter().enumerate() {
            // Still referenced by every group not yet rewritten.
            let refused = delete_connector(&router, &shared).await;
            assert_refused(
                &format!("{label}, {cleared} group(s) cleared"),
                &refused,
                &shared,
            );

            // The group keeps routing to the spare connector, so the write that clears the
            // reference is a narrowing of the routing, not only an emptying of it.
            let rewritten =
                write_group(&router, group_id, "group-rewritten", &[(spare.clone(), 7)]).await;
            assert_eq!(
                rewritten.status, 202,
                "case {label:?}: expected HTTP 202 rewriting group {group_id}, got {} with body {:?}",
                rewritten.status,
                String::from_utf8_lossy(&rewritten.body)
            );
        }

        let deleted = delete_connector(&router, &shared).await;
        assert_eq!(
            deleted.status, 204,
            "case {label:?}: expected HTTP 204 once no group routes to it, got {} with body {:?}",
            deleted.status,
            String::from_utf8_lossy(&deleted.body)
        );
        let gone = read_connector(&router, &shared).await;
        assert_eq!(
            gone.status, 404,
            "case {label:?}: expected the connector to be absent, got HTTP {}",
            gone.status
        );
        assert_eq!(
            gone.json(&label)["Message"],
            json!(connector_not_found_message(&shared)),
            "case {label:?}: expected the not-found sentence, got {}",
            gone.json(&label)["Message"]
        );

        // The spare connector is still routed to, so it is still protected.
        let spare_refused = delete_connector(&router, &spare).await;
        assert_refused(&format!("{label}, spare"), &spare_refused, &spare);
    }
}

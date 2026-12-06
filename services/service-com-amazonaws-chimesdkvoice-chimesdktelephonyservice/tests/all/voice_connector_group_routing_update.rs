// SPDX-License-Identifier: CC0-1.0

//! Rewriting a Voice Connector GROUP's routing, end to end over the wire.
//!
//! One rule: an update REPLACES the group's writable members — its name, the Voice
//! Connectors it routes to and the way calls are distributed over them — with what the
//! request carries, leaves the members the input does not carry (the group's id, its ARN and
//! its creation time) as they stand, and persists the result, so every later read reports
//! exactly that. The group has to exist, and so does every connector the new routing
//! references.
//!
//! The rows differ along the dimensions the rule generalises over: how many connectors the
//! routing names before and after the write (fewer, more, the same, none at all), whether
//! the priorities are stated or defaulted, the order the references are given in, whether a
//! distribution type is named, cleared or changed, and the name's form.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared
//! engine, the service, and the router dispatching signed restJson1 requests to it, so
//! routing, deserialization, the modelled constraints, the handler and the response envelope
//! are all exercised.

use serde_json::{json, Value};

use crate::voice_connector_group_deletion::{
    create_group, fetch_group, seed_connectors, BAD_REQUEST_CODE, CALL_DISTRIBUTION_TYPES,
    NOT_FOUND_CODE,
};
use crate::voice_connector_lifecycle::{call, emulator};

/// The most Voice Connectors ONE group routes to.
/// Source: `VoiceConnectorItem`'s own documentation — "Limit: 3 VoiceConnectorItems per
/// Voice Connector group" (`smithy_query(query="shape", shape="VoiceConnectorItem")`).
const MAX_ITEMS_PER_GROUP: usize = 3;

/// The priority an item carries when the request states none: the member's modelled
/// `@default` (`smithy_query(query="shape", shape="VoiceConnectorItem")`).
const DEFAULT_PRIORITY: i64 = 1;

/// The items a group's read must report for the `VoiceConnectorItems` a request carried:
/// the same references in the same order, each with the priority given or the default.
fn expected_items(requested: &Value) -> Value {
    let items: Vec<Value> = requested
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            json!({
                "VoiceConnectorId": item["VoiceConnectorId"],
                "Priority": item
                    .get("Priority")
                    .cloned()
                    .unwrap_or(json!(DEFAULT_PRIORITY)),
            })
        })
        .collect();
    json!(items)
}

/// RULE: an update replaces the group's writable members with what the request carries and
/// persists it, while the group's identity and creation time stay as they were.
#[tokio::test]
async fn an_update_replaces_the_routing_and_reads_back() {
    let router = emulator();
    let connectors = seed_connectors(&router, 3).await;

    // Each row: a label, the body the group is created with, and the body that updates it.
    let rows: Vec<(String, Value, Value)> = vec![
        (
            "one reference becomes another, name rewritten".to_string(),
            json!({
                "Name": "group-before",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[0] }],
            }),
            json!({
                "Name": "group-after",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[1], "Priority": 7 }],
            }),
        ),
        (
            "one reference grows to the documented maximum".to_string(),
            json!({
                "Name": "group-growing",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[0], "Priority": 1 }],
            }),
            json!({
                "Name": "group-grown",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[0],
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[0], "Priority": 1 },
                    { "VoiceConnectorId": connectors[1], "Priority": 2 },
                    { "VoiceConnectorId": connectors[2], "Priority": 3 },
                ],
            }),
        ),
        (
            "the maximum shrinks to one, references re-ordered".to_string(),
            json!({
                "Name": "group-shrinking",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[1],
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[0], "Priority": 1 },
                    { "VoiceConnectorId": connectors[1], "Priority": 2 },
                    { "VoiceConnectorId": connectors[2], "Priority": 3 },
                ],
            }),
            json!({
                "Name": "group-shrunk",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[1],
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[2] }],
            }),
        ),
        (
            "the distribution type is changed".to_string(),
            json!({
                "Name": "group-distributed",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[0],
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[1], "Priority": 2 }],
            }),
            json!({
                "Name": "group-redistributed",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[1],
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[1], "Priority": 2 },
                    { "VoiceConnectorId": connectors[0] },
                ],
            }),
        ),
        (
            "the distribution type is dropped".to_string(),
            json!({
                "Name": "group-with-a-type",
                "CallDistributionType": CALL_DISTRIBUTION_TYPES[1],
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[0] }],
            }),
            json!({
                "Name": "group-without-a-type",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[0] }],
            }),
        ),
        (
            "every reference is removed".to_string(),
            json!({
                "Name": "group-emptying",
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[0] },
                    { "VoiceConnectorId": connectors[1] },
                ],
            }),
            json!({ "Name": "group-emptied", "VoiceConnectorItems": [] }),
        ),
        (
            "a group created with no routing is given some".to_string(),
            json!({ "Name": "group-empty" }),
            json!({
                "Name": "group-filled",
                "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[2], "Priority": 99 }],
            }),
        ),
    ];

    for (case, created_body, update_body) in rows {
        let (id, created) = create_group(&router, &case, created_body).await;

        let reply = call(
            &router,
            "PUT",
            &format!("/voice-connector-groups/{id}"),
            Some(update_body.clone()),
        )
        .await;
        assert_eq!(
            reply.status, 202,
            "case {case:?}: expected HTTP 202, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let updated = reply.json(&case)["VoiceConnectorGroup"].clone();

        assert_eq!(
            updated["Name"], update_body["Name"],
            "case {case:?}: expected the submitted Name, got {updated}"
        );
        assert_eq!(
            updated["VoiceConnectorItems"],
            expected_items(&update_body["VoiceConnectorItems"]),
            "case {case:?}: expected the items the request named, got {updated}"
        );
        assert_eq!(
            updated["CallDistributionType"],
            update_body
                .get("CallDistributionType")
                .cloned()
                .unwrap_or(Value::Null),
            "case {case:?}: expected the submitted CallDistributionType, got {updated}"
        );
        // Identity and creation time are the group's, not the request's.
        assert_eq!(
            updated["VoiceConnectorGroupId"], created["VoiceConnectorGroupId"],
            "case {case:?}: the group's id changed: {updated}"
        );
        assert_eq!(
            updated["VoiceConnectorGroupArn"], created["VoiceConnectorGroupArn"],
            "case {case:?}: the group's ARN changed: {updated}"
        );
        assert_eq!(
            updated["CreatedTimestamp"], created["CreatedTimestamp"],
            "case {case:?}: the group's creation time changed: {updated}"
        );

        // The write is in state, not just in the answer.
        assert_eq!(
            fetch_group(&router, &case, &id).await,
            updated,
            "case {case:?}: the read-back does not match the update's answer"
        );
    }
}

/// RULE (the refusal half): an update of a group nothing holds is the not-found refusal, and
/// one whose new routing names a connector nothing holds is the unresolved reference — in
/// both cases nothing is written.
#[tokio::test]
async fn an_update_resolves_the_group_and_its_references() {
    let router = emulator();
    let connectors = seed_connectors(&router, 1).await;
    let (id, created) = create_group(
        &router,
        "seed group",
        json!({
            "Name": "group-to-keep",
            "VoiceConnectorItems": [{ "VoiceConnectorId": connectors[0] }],
        }),
    )
    .await;

    // A group id no record holds, in several forms.
    for absent_group in [
        "abcdef0123456789abcde",
        "0a1b2c3d-4e5f-6a7b-8c9d-0e1f2a3b4c5d",
        "a-group-id-nothing-holds",
    ] {
        let case = format!("PUT /voice-connector-groups/{absent_group}");
        let reply = call(
            &router,
            "PUT",
            &format!("/voice-connector-groups/{absent_group}"),
            Some(json!({ "Name": "whatever", "VoiceConnectorItems": [] })),
        )
        .await;
        assert_eq!(
            reply.status, 404,
            "case {case:?}: expected HTTP 404, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let body = reply.json(&case);
        assert_eq!(
            body["Code"],
            json!(NOT_FOUND_CODE),
            "case {case:?}: expected the {NOT_FOUND_CODE} code, got {body}"
        );
        // The group UPDATE's own sentence, which carries the id bare: the three group
        // operations word this refusal differently, and
        // `crate::voice_connector_group_not_found` pins all three.
        let expected = format!("Could not find VoiceConnectorGroup for {absent_group}");
        assert_eq!(
            body["Message"],
            json!(expected),
            "case {case:?}: expected {expected:?}, got {body}"
        );
    }

    // A routing reference no connector holds, wherever it sits in the list.
    let absent = "abcdef0123456789abcde";
    let other_absent = "0a1b2c3d-4e5f-6a7b-8c9d-0e1f2a3b4c5d";
    let rows: Vec<(String, Value, &str)> = vec![
        (
            "the only new reference is absent".to_string(),
            json!({
                "Name": "group-to-keep",
                "VoiceConnectorItems": [{ "VoiceConnectorId": absent }],
            }),
            absent,
        ),
        (
            "the absent reference follows one that resolves".to_string(),
            json!({
                "Name": "group-to-keep",
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": connectors[0] },
                    { "VoiceConnectorId": other_absent },
                ],
            }),
            other_absent,
        ),
        (
            "the first absent reference of two".to_string(),
            json!({
                "Name": "group-to-keep",
                "VoiceConnectorItems": [
                    { "VoiceConnectorId": absent },
                    { "VoiceConnectorId": other_absent },
                ],
            }),
            absent,
        ),
    ];
    for (case, body, named) in rows {
        let reply = call(
            &router,
            "PUT",
            &format!("/voice-connector-groups/{id}"),
            Some(body),
        )
        .await;
        assert_eq!(
            reply.status, 404,
            "case {case:?}: expected HTTP 404, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let answered = reply.json(&case);
        assert_eq!(
            answered["Resource"],
            json!(named),
            "case {case:?}: expected the unresolved identifier {named:?}, got {answered}"
        );
        assert_eq!(
            fetch_group(&router, &case, &id).await,
            created,
            "case {case:?}: the refused update changed the stored group"
        );
    }

    // One reference past the documented per-group maximum is the request-level refusal.
    let too_many: Vec<Value> = (0..=MAX_ITEMS_PER_GROUP)
        .map(|_| json!({ "VoiceConnectorId": connectors[0] }))
        .collect();
    let case = "one reference past the per-group maximum";
    let reply = call(
        &router,
        "PUT",
        &format!("/voice-connector-groups/{id}"),
        Some(json!({ "Name": "group-to-keep", "VoiceConnectorItems": too_many })),
    )
    .await;
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let body = reply.json(case);
    assert_eq!(
        body["Code"],
        json!(BAD_REQUEST_CODE),
        "case {case:?}: expected the {BAD_REQUEST_CODE} code, got {body}"
    );
    assert!(
        body["Message"]
            .as_str()
            .is_some_and(|message| message.contains(&format!("maximum of {MAX_ITEMS_PER_GROUP}"))),
        "case {case:?}: expected the sentence to state the maximum, got {body}"
    );
    assert_eq!(
        fetch_group(&router, case, &id).await,
        created,
        "case {case:?}: the refused update changed the stored group"
    );
}

/// RULE (the two operations together): a group whose routing an update removed is then
/// deleted, because what blocked the delete was the association and nothing else.
#[tokio::test]
async fn a_group_emptied_by_an_update_can_then_be_deleted() {
    let router = emulator();
    let connectors = seed_connectors(&router, MAX_ITEMS_PER_GROUP).await;

    // One row per starting item count, so the unblocking holds however much was attached.
    for count in 1..=MAX_ITEMS_PER_GROUP {
        let case = format!("a group of {count} item(s) emptied by an update");
        let items: Vec<Value> = connectors[..count]
            .iter()
            .map(|id| json!({ "VoiceConnectorId": id }))
            .collect();
        let (id, _created) = create_group(
            &router,
            &case,
            json!({ "Name": "group-to-empty", "VoiceConnectorItems": items }),
        )
        .await;

        let emptied = call(
            &router,
            "PUT",
            &format!("/voice-connector-groups/{id}"),
            Some(json!({ "Name": "group-to-empty", "VoiceConnectorItems": [] })),
        )
        .await;
        assert_eq!(
            emptied.status, 202,
            "case {case:?}: expected HTTP 202, got {} with body {:?}",
            emptied.status,
            String::from_utf8_lossy(&emptied.body)
        );
        assert_eq!(
            emptied.json(&case)["VoiceConnectorGroup"]["VoiceConnectorItems"],
            json!([]),
            "case {case:?}: expected the routing to be empty after the update"
        );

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
    }
}

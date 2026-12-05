// SPDX-License-Identifier: CC0-1.0

//! The FORM of the `Id` every multicast-group operation addresses a group by, end to end
//! over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with
//! a signed `http::Request` — so what is asserted is what an SDK client sees, not a
//! handler return value.
//!
//! The rule under test, asserted over a SET of ids and over EVERY operation that addresses
//! a group by that `@httpLabel`: the two negative classes of that label stay apart. An id
//! that is NOT in the form this service mints (the canonical hyphenated form of a uuid) is
//! malformed input — HTTP 400, code `ValidationException`, the service's fixed
//! bad-request sentence — refused before any lookup, so nothing is read, written or
//! removed; an id that IS in that form but names no group the account holds is the
//! modelled HTTP 404 `ResourceNotFoundException`, carrying the resource kind and the id
//! the request addressed.
//!
//! The malformed rows span the ways an id can leave the minted form (hyphens stripped,
//! truncated, lengthened, non-hexadecimal digits, a name where an id belongs, the
//! brace- and urn-wrapped forms a lenient uuid parser would still accept), and the
//! not-found rows span the forms the store does resolve against (never minted, upper-cased
//! digits, a deleted group).

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE wire harness this crate's suites share, and the multicast seeding helpers from
// the group suite.
use super::destination_and_wireless_device_lifecycle::{call, error_code};
use super::multicast_group_lifecycle::{date_time_in, router_with_engine, seed_group, start_session};

/// The lifecycle tokens the service declares, so the suite asserts what the implementation
/// publishes rather than tokens copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    MULTICAST_GROUP_STATUS_PENDING, MULTICAST_GROUP_STATUS_SESSION_WAITING,
};

/// The sentence a request whose group `Id` is not in the minted form is refused with:
/// wholly fixed text, interpolating neither the id nor a member name.
///
/// RECORDED: a multicast-group session call addressing a group by a well-formed id with
/// its dashes stripped is answered 400 with code `ValidationException` and exactly this
/// message. Written out here rather than read from the service, so the wording itself is
/// pinned by the test.
const BAD_REQUEST_MESSAGE: &str = "Bad Request";

/// A router for this service, on the shared engine its handlers read.
fn router() -> MultiServiceRouter {
    router_with_engine().0
}

/// Every operation that addresses a multicast group by the `Id` `@httpLabel`, as
/// `(operation, method, uri built from the id, body)`.
///
/// Source: `smithy_query(query="operation", operation="GetMulticastGroup,...")` — the nine
/// operations whose input binds `Id` to a path label targeting `MulticastGroupId`.
fn addressing_calls(id: &str, device_id: &str) -> Vec<(&'static str, Method, String, Option<Value>)> {
    vec![
        (
            "GetMulticastGroup",
            Method::GET,
            format!("/multicast-groups/{id}"),
            None,
        ),
        (
            "UpdateMulticastGroup",
            Method::PATCH,
            format!("/multicast-groups/{id}"),
            Some(json!({ "Description": "nothing to patch" })),
        ),
        (
            "DeleteMulticastGroup",
            Method::DELETE,
            format!("/multicast-groups/{id}"),
            None,
        ),
        (
            "GetMulticastGroupSession",
            Method::GET,
            format!("/multicast-groups/{id}/session"),
            None,
        ),
        (
            "StartMulticastGroupSession",
            Method::PUT,
            format!("/multicast-groups/{id}/session"),
            Some(json!({
                "LoRaWAN": {
                    "DlDr": 8,
                    "DlFreq": 923_300_000_i64,
                    "SessionStartTime": date_time_in(std::time::Duration::from_secs(45 * 60)),
                    "SessionTimeout": 64,
                }
            })),
        ),
        (
            "CancelMulticastGroupSession",
            Method::DELETE,
            format!("/multicast-groups/{id}/session"),
            None,
        ),
        (
            "SendDataToMulticastGroup",
            Method::POST,
            format!("/multicast-groups/{id}/data"),
            Some(json!({
                "PayloadData": "QUJD",
                "WirelessMetadata": { "LoRaWAN": { "FPort": 1 } },
            })),
        ),
        (
            "AssociateWirelessDeviceWithMulticastGroup",
            Method::PUT,
            format!("/multicast-groups/{id}/wireless-device"),
            Some(json!({ "WirelessDeviceId": device_id })),
        ),
        (
            "DisassociateWirelessDeviceFromMulticastGroup",
            Method::DELETE,
            format!("/multicast-groups/{id}/wireless-devices/{device_id}"),
            None,
        ),
    ]
}

/// The group's reported lifecycle status and session plan, from its own reader.
async fn reported_group(router: &MultiServiceRouter, id: &str) -> Value {
    let (status, fetched) = call(router, Method::GET, &format!("/multicast-groups/{id}"), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reading group {id}: expected 200, got {status} {fetched}"
    );
    fetched
}

/// The session reader's answer for `id`.
async fn get_session(router: &MultiServiceRouter, id: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        &format!("/multicast-groups/{id}/session"),
        None,
    )
    .await
}

/// An `Id` that is not in the form this service mints is refused as malformed INPUT by
/// every operation that addresses a group by that label — 400 `ValidationException` with
/// the service's fixed bad-request sentence — and the refusal touches nothing: the group
/// whose id each malformed row is derived from keeps its session and its membership.
#[tokio::test]
async fn a_group_id_not_in_the_minted_form_is_refused_as_bad_input() {
    let router = router();
    let held = seed_group(&router, 9, 925_100_000).await;
    let (status, body) = start_session(
        &router,
        &held,
        json!({
            "DlDr": 8,
            "DlFreq": 923_300_000_i64,
            "SessionStartTime": date_time_in(std::time::Duration::from_secs(45 * 60)),
            "SessionTimeout": 64,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "seeding a scheduled session: expected 204, got {status} {body}"
    );
    let before = get_session(&router, &held).await.1;

    // (case, the id the request addresses) — every row is inside the member's published
    // `@length 0..256`, so none of them is refused by the modelled length constraint.
    let cases: Vec<(&str, String)> = vec![
        ("the held id with its hyphens stripped", held.replace('-', "")),
        (
            "the held id with its hyphens stripped and upper-cased",
            held.replace('-', "").to_uppercase(),
        ),
        ("the held id truncated", held[..held.len() - 1].to_string()),
        ("the held id with one digit too many", format!("{held}0")),
        (
            "the held id with its hyphens misplaced",
            format!("{}-{}", &held[..7], &held[8..]),
        ),
        ("a name where an id belongs", "not-a-group".to_string()),
        ("a single character", "A".to_string()),
        (
            "the brace-wrapped uuid form",
            format!("{{{held}}}"),
        ),
        ("the urn uuid form", format!("urn:uuid:{held}")),
        (
            "a minted-form id with a non-hexadecimal digit",
            "0000000g-0000-4000-8000-000000000000".to_string(),
        ),
    ];

    for (case, id) in cases {
        for (operation, method, uri, body) in addressing_calls(&id, "wd-unused") {
            let (status, answered) = call(&router, method, &uri, body).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "case {case:?} on {operation}: expected 400 for id {id:?}, got {status} \
                 {answered}"
            );
            assert_eq!(
                error_code(&answered),
                "ValidationException",
                "case {case:?} on {operation}: expected ValidationException, got {answered}"
            );
            assert_eq!(
                answered["Message"].as_str(),
                Some(BAD_REQUEST_MESSAGE),
                "case {case:?} on {operation}: expected the bad-request sentence, got {:?}",
                answered["Message"]
            );
            // The refusal is of the REQUEST, so it interpolates neither the id nor a
            // member name: a caller cannot read a resource kind or id out of it.
            assert!(
                answered.get("ResourceId").is_none() && answered.get("ResourceType").is_none(),
                "case {case:?} on {operation}: a malformed-input refusal must name no \
                 resource, got {answered}"
            );
        }
    }

    // Nothing the refused calls addressed was read, written or removed: the group still
    // holds the session that was scheduled on it, in the status that went with it.
    let after = get_session(&router, &held).await.1;
    assert_eq!(
        after, before,
        "the refused calls must leave the scheduled session untouched, got {after}"
    );
    let group = reported_group(&router, &held).await;
    assert_eq!(
        group["Status"].as_str(),
        Some(MULTICAST_GROUP_STATUS_SESSION_WAITING),
        "the refused calls must leave the group's status untouched, got {group}"
    );
}

/// An `Id` that IS in the minted form but names no group the account holds stays the
/// modelled 404, worded as this service words an absent resource — the class a malformed
/// id must not collapse into.
#[tokio::test]
async fn a_minted_form_group_id_the_account_does_not_hold_is_not_found() {
    let router = router();
    let deleted = seed_group(&router, 9, 925_100_000).await;
    let (status, body) = call(
        &router,
        Method::DELETE,
        &format!("/multicast-groups/{deleted}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "deleting the group: expected 204, got {status} {body}"
    );
    let held = seed_group(&router, 9, 925_100_000).await;

    // (case, the id the request addresses)
    let cases: Vec<(&str, String)> = vec![
        (
            "an id no create ever minted",
            "d84bf2fb-23ff-4ab2-b695-107000e318dd".to_string(),
        ),
        (
            "a minted-form id whose digits are upper-cased",
            held.to_uppercase(),
        ),
        ("the id of a group that was deleted", deleted),
    ];

    for (case, id) in cases {
        for (operation, method, uri, body) in addressing_calls(&id, "wd-unused") {
            let (status, answered) = call(&router, method, &uri, body).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "case {case:?} on {operation}: expected 404 for id {id:?}, got {status} \
                 {answered}"
            );
            assert_eq!(
                error_code(&answered),
                "ResourceNotFoundException",
                "case {case:?} on {operation}: expected ResourceNotFoundException, got \
                 {answered}"
            );
            assert_eq!(
                answered["Message"].as_str(),
                Some(
                    format!(
                        "Cannot complete the step because resource is not found, with \
                         resource type MulticastGroup, resource Id {id}"
                    )
                    .as_str()
                ),
                "case {case:?} on {operation}: expected the not-found sentence, got {:?}",
                answered["Message"]
            );
            assert_eq!(
                (
                    answered["ResourceId"].as_str(),
                    answered["ResourceType"].as_str()
                ),
                (Some(id.as_str()), Some("MulticastGroup")),
                "case {case:?} on {operation}: expected the refusal to name the addressed \
                 group, got {answered}"
            );
        }
    }
}

/// The cancel-then-verify flow a client performs across the two classes: a cancel on a
/// malformed id is refused as bad input and cancels nothing, a cancel on a minted-form id
/// the account does not hold is a 404 and cancels nothing, and the cancel on the group's
/// own id drops its session and hands its status back.
#[tokio::test]
async fn only_the_cancel_on_the_held_id_drops_the_session() {
    let router = router();
    let id = seed_group(&router, 9, 925_100_000).await;
    let scheduled_start = date_time_in(std::time::Duration::from_secs(45 * 60));
    let (status, body) = start_session(
        &router,
        &id,
        json!({
            "DlDr": 8,
            "DlFreq": 923_300_000_i64,
            "SessionStartTime": scheduled_start.clone(),
            "SessionTimeout": 64,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "scheduling the session: expected 204, got {status} {body}"
    );

    // (case, the id the cancel addresses, the status it must answer, the error code it
    // must carry — `None` for the accepted cancel)
    let cases: Vec<(&str, String, StatusCode, Option<&str>)> = vec![
        (
            "the held id with its hyphens stripped",
            id.replace('-', ""),
            StatusCode::BAD_REQUEST,
            Some("ValidationException"),
        ),
        (
            "a minted-form id the account does not hold",
            "6f6f2e28-7b0f-4c2b-9d3a-1f0a5c7b6f10".to_string(),
            StatusCode::NOT_FOUND,
            Some("ResourceNotFoundException"),
        ),
        ("the group's own id", id.clone(), StatusCode::NO_CONTENT, None),
    ];

    for (case, addressed, expected_status, expected_code) in cases {
        let (status, body) = call(
            &router,
            Method::DELETE,
            &format!("/multicast-groups/{addressed}/session"),
            None,
        )
        .await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {expected_status}, got {status} {body}"
        );
        if let Some(code) = expected_code {
            assert_eq!(
                error_code(&body),
                code,
                "case {case:?}: expected {code}, got {body}"
            );
            // A refused cancel touches nothing: the session is still the one scheduled.
            let (status, session) = get_session(&router, &id).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "case {case:?}: reading the session must answer 200, got {status} {session}"
            );
            assert_eq!(
                session["LoRaWAN"]["SessionStartTime"].as_str(),
                Some(scheduled_start.as_str()),
                "case {case:?}: a refused cancel must leave the scheduled start instant, \
                 got {session}"
            );
            let group = reported_group(&router, &id).await;
            assert_eq!(
                group["Status"].as_str(),
                Some(MULTICAST_GROUP_STATUS_SESSION_WAITING),
                "case {case:?}: a refused cancel must leave the group's status, got {group}"
            );
        } else {
            let (status, session) = get_session(&router, &id).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "case {case:?}: reading the session must answer 200, got {status} {session}"
            );
            assert_ne!(
                session["LoRaWAN"]["SessionStartTime"].as_str(),
                Some(scheduled_start.as_str()),
                "case {case:?}: the accepted cancel must leave no scheduled start instant \
                 to report, got {session}"
            );
            let group = reported_group(&router, &id).await;
            assert_eq!(
                group["Status"].as_str(),
                Some(MULTICAST_GROUP_STATUS_PENDING),
                "case {case:?}: the accepted cancel must hand the status back, got {group}"
            );
        }
    }
}

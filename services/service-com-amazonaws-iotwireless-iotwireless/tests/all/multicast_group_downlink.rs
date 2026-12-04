// SPDX-License-Identifier: CC0-1.0

//! The multicast downlink `SendDataToMulticastGroup` carries, end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with an
//! `http::Request` — so what is asserted is what an SDK client sees, not a handler return
//! value.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded request: a
//! multicast downlink is transmitted by the addressed group's multicast SESSION, so it is
//! served only while one is open — from the instant the accepted session was scheduled to
//! start until that session's `SessionTimeout` has elapsed — recorded on the group under the
//! `MessageId` the call answers with; outside an open session it is refused on the lifecycle
//! state the group is in, which is the same state the group's own reader reports, and for an
//! `Id` the account does not hold it is the service's not-found refusal. A refusal records
//! nothing.
//!
//! The cases vary the payload across its published length bound, whether the send names a
//! LoRaWAN port and where in its published range, the session length across its published
//! range, WHY no session is open (never scheduled, scheduled but not yet started, started
//! and since closed, started and cancelled), why a group does not resolve (never created,
//! deleted), and how many downlinks one group has carried (none, one, several, past the log's
//! ceiling).
//!
//! The clock is driven rather than waited on: the service accepts a `SessionStartTime` only
//! at least `MULTICAST_SESSION_MIN_LEAD` ahead, so a case that needs an OPEN session schedules
//! one the way a client does and then moves the stored start instant back, which is the same
//! instant the handler compares the clock against. Nothing sleeps and nothing asserts on
//! elapsed time.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE wire harness this crate's suites share, and the multicast seeding helpers from the
// group suite.
use super::destination_and_wireless_device_lifecycle::{call, error_code, is_uuid_shaped};
use super::multicast_group_lifecycle::{date_time_in, router_with_engine, seed_group, start_session};

/// The lifecycle tokens, the schedule window and the log ceiling the service declares, so
/// the suite asserts what the implementation publishes rather than values copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    service_state, MAX_MULTICAST_DOWNLINK_LOG, MULTICAST_GROUP_STATUS_IN_SESSION,
    MULTICAST_GROUP_STATUS_PENDING, MULTICAST_GROUP_STATUS_SESSION_WAITING,
    MULTICAST_SESSION_MIN_LEAD,
};

/// `PayloadData`'s published length ceiling.
/// Source: `smithy_query(query="operation", operation="SendDataToMulticastGroup")`.
const PAYLOAD_DATA_MAX_LEN: usize = 2048;

/// `LoRaWANMulticastMetadata$FPort`'s published range.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastMetadata")`.
const F_PORT_MIN: i64 = 1;
const F_PORT_MAX: i64 = 223;

/// `LoRaWANMulticastSession$SessionTimeout`'s published range, in seconds.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SESSION_TIMEOUT_MIN: i64 = 60;
const SESSION_TIMEOUT_MAX: i64 = 172_800;

/// The channel every session in this suite is scheduled on: inside the published ranges of
/// `DlDr` (0..15) and `DlFreq` (100000000..1000000000), from the same source.
const DL_DR: i64 = 8;
const DL_FREQ: i64 = 923_300_000;

/// AWS's sentence for an operation the addressed multicast group's CURRENT lifecycle state
/// does not admit, spelled out here — AWS's own spelling of "sate" included — so the suite
/// pins the wording rather than whatever the service emits.
fn state_refusal(id: &str, state: &str) -> String {
    format!(
        "operation is not allowed in current sate. ResourceType: MulticastGroup, \
         ResourceId: {id}, state: {state}"
    )
}

/// AWS's sentence for a multicast group the account does not hold, pinned the same way.
fn not_found_message(id: &str) -> String {
    format!(
        "Cannot complete the step because resource is not found, with resource type \
         MulticastGroup, resource Id {id}"
    )
}

/// `SendDataToMulticastGroup` over the wire.
async fn send(router: &MultiServiceRouter, group: &str, body: Value) -> (StatusCode, Value) {
    call(
        router,
        Method::POST,
        &format!("/multicast-groups/{group}/data"),
        Some(body),
    )
    .await
}

/// `GetMulticastGroup`'s reported `Status`.
async fn reported_status(router: &MultiServiceRouter, group: &str) -> String {
    let (status, fetched) = call(
        router,
        Method::GET,
        &format!("/multicast-groups/{group}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reading group {group}: expected 200, got {status} {fetched}"
    );
    fetched["Status"].as_str().unwrap_or_default().to_string()
}

/// The whole downlink session plan, scheduled `lead` ahead of now for `timeout` seconds.
fn session_plan(timeout: i64, lead: Duration) -> Value {
    json!({
        "DlDr": DL_DR,
        "DlFreq": DL_FREQ,
        "SessionStartTime": date_time_in(lead),
        "SessionTimeout": timeout,
    })
}

/// Schedule a session on `group` for `timeout` seconds, the way a client does — inside the
/// published window — and leave it waiting for its start time.
async fn schedule(router: &MultiServiceRouter, group: &str, timeout: i64) {
    let (status, body) = start_session(
        router,
        group,
        session_plan(timeout, MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(600)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "scheduling a session on {group}: expected 204, got {status} {body}"
    );
}

/// Move the session stored on `group` so that it OPENED `elapsed` ago.
///
/// The one step of the lifecycle a client cannot drive: the service accepts a start time only
/// at least [`MULTICAST_SESSION_MIN_LEAD`] ahead, so the session a case needs OPEN is
/// scheduled over the wire and then re-based here against the clock the handler reads. No
/// case waits for the clock.
///
/// Shared with the sibling session suites, which need that same one step for the same reason.
pub(crate) fn opened_ago(engine: &Arc<engine::InMemoryEngine>, group: &str, elapsed: Duration) {
    let state = service_state(&**engine).expect("the iotwireless store");
    let mut store = state.lock();
    let session = store
        .multicast_groups
        .get_mut(group)
        .expect("a stored group")
        .session
        .as_mut()
        .expect("a scheduled session");
    session.start_time = SystemTime::now() - elapsed;
}

/// The downlinks `group` has recorded, oldest first, as `(MessageId, PayloadData, FPort)`.
fn recorded(engine: &Arc<engine::InMemoryEngine>, group: &str) -> Vec<(String, String, Option<i32>)> {
    let state = service_state(&**engine).expect("the iotwireless store");
    let store = state.lock();
    store
        .multicast_groups
        .get(group)
        .expect("a stored group")
        .sent_multicast_downlinks()
        .iter()
        .map(|message| {
            (
                message.message_id.clone(),
                message.payload_data.clone(),
                message.f_port,
            )
        })
        .collect()
}

/// A base64 `PayloadData` of exactly `len` characters, which the published pattern admits in
/// groups of four.
fn payload_of(len: usize) -> String {
    "QUJD".repeat(len / 4)
}

/// One send against an open session: what it carries, and the port the record must hold.
struct SendCase {
    case: &'static str,
    payload: String,
    metadata: Value,
    f_port: Option<i32>,
}

/// The sends an open session is driven with: the empty payload and one at the published length
/// ceiling, a port at each end of its published range, metadata carrying no LoRaWAN block at
/// all, and a LoRaWAN block naming no port.
fn send_cases() -> Vec<SendCase> {
    vec![
        SendCase {
            case: "a frame on the lowest port",
            payload: "3q2+7w==".to_string(),
            metadata: json!({ "LoRaWAN": { "FPort": F_PORT_MIN } }),
            f_port: Some(F_PORT_MIN as i32),
        },
        SendCase {
            case: "a frame on the highest port",
            payload: "QQ==".to_string(),
            metadata: json!({ "LoRaWAN": { "FPort": F_PORT_MAX } }),
            f_port: Some(F_PORT_MAX as i32),
        },
        SendCase {
            case: "an empty payload, no LoRaWAN block",
            payload: String::new(),
            metadata: json!({}),
            f_port: None,
        },
        SendCase {
            case: "a LoRaWAN block naming no port",
            payload: "QUJD".to_string(),
            metadata: json!({ "LoRaWAN": {} }),
            f_port: None,
        },
        SendCase {
            case: "a payload at the published length ceiling",
            payload: payload_of(PAYLOAD_DATA_MAX_LEN),
            metadata: json!({ "LoRaWAN": { "FPort": 42 } }),
            f_port: Some(42),
        },
    ]
}

/// A group whose multicast session is OPEN serves the downlink: 201 with a fresh `MessageId`,
/// and the frame recorded on the group under that id, in send order.
#[tokio::test]
async fn a_downlink_to_an_open_session_is_served_and_recorded() {
    let (router, engine) = router_with_engine();
    let group = seed_group(&router, DL_DR, DL_FREQ).await;
    schedule(&router, &group, SESSION_TIMEOUT_MAX).await;
    opened_ago(&engine, &group, Duration::from_secs(1));

    assert_eq!(
        reported_status(&router, &group).await,
        MULTICAST_GROUP_STATUS_IN_SESSION,
        "case \"an open session\": the group must report the in-session state while its \
         session is open"
    );

    let cases = send_cases();
    let mut ids: Vec<String> = Vec::new();
    for case in &cases {
        let (status, body) = send(
            &router,
            &group,
            json!({ "PayloadData": case.payload, "WirelessMetadata": case.metadata }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {:?}: expected 201 while the session is open, got {status} {body}",
            case.case
        );
        let message_id = body["MessageId"].as_str().unwrap_or_default().to_string();
        assert!(
            is_uuid_shaped(&message_id),
            "case {:?}: expected a minted MessageId, got {:?}",
            case.case,
            body["MessageId"]
        );
        assert!(
            !ids.contains(&message_id),
            "case {:?}: every send must answer with its own MessageId, got the repeat \
             {message_id:?}",
            case.case
        );
        ids.push(message_id);
    }

    let recorded = recorded(&engine, &group);
    assert_eq!(
        recorded.len(),
        cases.len(),
        "case \"the whole plan\": expected {} recorded downlinks, got {:?}",
        cases.len(),
        recorded
    );
    for (index, case) in cases.iter().enumerate() {
        let actual = &recorded[index];
        assert_eq!(
            (actual.0.as_str(), actual.1.as_str(), actual.2),
            (ids[index].as_str(), case.payload.as_str(), case.f_port),
            "case {:?}: expected the record ({:?}, the sent payload, {:?}), got {actual:?}",
            case.case,
            ids[index],
            case.f_port
        );
    }
}

/// One reason no session is open, and the lifecycle state the group is in because of it.
struct RefusalCase {
    case: &'static str,
    /// Whether a session is scheduled first, and for how many seconds.
    schedule: Option<i64>,
    /// How long ago the scheduled session opened, where the case moves it there.
    opened_ago: Option<Duration>,
    /// Whether the case cancels the session before sending.
    cancel: bool,
    expected_state: &'static str,
}

/// A downlink is refused on the group's CURRENT state whenever no session is open — whatever
/// the reason — and the refusal records nothing.
#[tokio::test]
async fn a_downlink_without_an_open_session_is_refused_on_the_groups_state() {
    let (router, engine) = router_with_engine();

    let cases = vec![
        RefusalCase {
            case: "no session was ever scheduled",
            schedule: None,
            opened_ago: None,
            cancel: false,
            expected_state: MULTICAST_GROUP_STATUS_PENDING,
        },
        RefusalCase {
            case: "a session is scheduled but has not started",
            schedule: Some(SESSION_TIMEOUT_MIN),
            opened_ago: None,
            cancel: false,
            expected_state: MULTICAST_GROUP_STATUS_SESSION_WAITING,
        },
        RefusalCase {
            case: "the shortest session has closed again",
            schedule: Some(SESSION_TIMEOUT_MIN),
            opened_ago: Some(Duration::from_secs(SESSION_TIMEOUT_MIN as u64 + 1)),
            cancel: false,
            expected_state: MULTICAST_GROUP_STATUS_PENDING,
        },
        RefusalCase {
            case: "the longest session has closed again",
            schedule: Some(SESSION_TIMEOUT_MAX),
            opened_ago: Some(Duration::from_secs(SESSION_TIMEOUT_MAX as u64 + 1)),
            cancel: false,
            expected_state: MULTICAST_GROUP_STATUS_PENDING,
        },
        RefusalCase {
            case: "an open session was cancelled",
            schedule: Some(SESSION_TIMEOUT_MAX),
            opened_ago: Some(Duration::from_secs(1)),
            cancel: true,
            expected_state: MULTICAST_GROUP_STATUS_PENDING,
        },
    ];

    for case in cases {
        let name = case.case;
        let group = seed_group(&router, DL_DR, DL_FREQ).await;
        if let Some(timeout) = case.schedule {
            schedule(&router, &group, timeout).await;
        }
        if let Some(elapsed) = case.opened_ago {
            opened_ago(&engine, &group, elapsed);
        }
        if case.cancel {
            let (status, body) = call(
                &router,
                Method::DELETE,
                &format!("/multicast-groups/{group}/session"),
                None,
            )
            .await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {name:?}: cancelling the session must answer 204, got {status} {body}"
            );
        }

        assert_eq!(
            reported_status(&router, &group).await,
            case.expected_state,
            "case {name:?}: the group must report the state the refusal names"
        );

        let (status, body) = send(
            &router,
            &group,
            json!({
                "PayloadData": "3q2+7w==",
                "WirelessMetadata": { "LoRaWAN": { "FPort": F_PORT_MIN } },
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {name:?}: expected 400 with no session open, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {name:?}: expected ValidationException, got {body}"
        );
        assert_eq!(
            body["Message"].as_str(),
            Some(state_refusal(&group, case.expected_state).as_str()),
            "case {name:?}: expected the current-state sentence, got {:?}",
            body["Message"]
        );
        assert!(
            recorded(&engine, &group).is_empty(),
            "case {name:?}: a refused send must record nothing, got {:?}",
            recorded(&engine, &group)
        );
    }
}

/// A session that CLOSES stops serving downlinks without un-recording the ones it carried.
#[tokio::test]
async fn a_session_serves_until_it_closes_and_keeps_what_it_carried() {
    let (router, engine) = router_with_engine();
    let group = seed_group(&router, DL_DR, DL_FREQ).await;
    schedule(&router, &group, SESSION_TIMEOUT_MIN).await;
    opened_ago(&engine, &group, Duration::from_secs(1));

    let (status, body) = send(
        &router,
        &group,
        json!({ "PayloadData": "QUJD", "WirelessMetadata": { "LoRaWAN": { "FPort": 1 } } }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "case \"inside the session\": expected 201, got {status} {body}"
    );
    let served = body["MessageId"].as_str().unwrap_or_default().to_string();

    // The same session, one second past its published length: nothing was called in between,
    // so only the clock closed it.
    opened_ago(
        &engine,
        &group,
        Duration::from_secs(SESSION_TIMEOUT_MIN as u64 + 1),
    );
    let (status, body) = send(
        &router,
        &group,
        json!({ "PayloadData": "QUJD", "WirelessMetadata": { "LoRaWAN": { "FPort": 1 } } }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "case \"past the session's timeout\": expected 400, got {status} {body}"
    );

    let recorded = recorded(&engine, &group);
    assert_eq!(
        recorded.iter().map(|m| m.0.clone()).collect::<Vec<_>>(),
        vec![served.clone()],
        "case \"past the session's timeout\": the closed session must keep exactly the \
         downlink it carried, got {recorded:?}"
    );
}

/// A multicast group the account does not hold is the service's not-found refusal, whether it
/// was never created or has been deleted — and nothing is recorded for it.
#[tokio::test]
async fn a_downlink_to_a_group_the_account_does_not_hold_is_not_found() {
    let (router, engine) = router_with_engine();

    // A group created, used and then deleted, so the case covers an id that DID resolve.
    let deleted = seed_group(&router, DL_DR, DL_FREQ).await;
    schedule(&router, &deleted, SESSION_TIMEOUT_MAX).await;
    opened_ago(&engine, &deleted, Duration::from_secs(1));
    let (status, body) = send(
        &router,
        &deleted,
        json!({ "PayloadData": "QUJD", "WirelessMetadata": { "LoRaWAN": { "FPort": 1 } } }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "seeding the deleted-group case: expected 201 while its session was open, got \
         {status} {body}"
    );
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
        "seeding the deleted-group case: expected 204 from the delete, got {status} {body}"
    );

    let cases = vec![
        ("a uuid-shaped id nothing minted", "00000000-0000-4000-8000-0000000000bb".to_string()),
        // An id in the minted form but with its hexadecimal digits upper-cased: a form the
        // store resolves against, so it is a miss rather than the malformed-id refusal the
        // `multicast_group_id_form` suite covers.
        (
            "a minted-form id in the wrong case",
            "AAAAAAAA-BBBB-4CCC-8DDD-EEEEEEEEEEEE".to_string(),
        ),
        ("a group that has been deleted", deleted),
    ];

    for (name, id) in cases {
        let (status, body) = send(
            &router,
            &id,
            json!({
                "PayloadData": "3q2+7w==",
                "WirelessMetadata": { "LoRaWAN": { "FPort": F_PORT_MAX } },
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "case {name:?}: expected 404 for {id}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {name:?}: expected ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            body["Message"].as_str(),
            Some(not_found_message(&id).as_str()),
            "case {name:?}: expected the not-found sentence, got {:?}",
            body["Message"]
        );
        assert_eq!(
            (body["ResourceId"].as_str(), body["ResourceType"].as_str()),
            (Some(id.as_str()), Some("MulticastGroup")),
            "case {name:?}: expected the refusal to carry the group and its resource type, \
             got {body}"
        );
    }
}

/// The per-group downlink record is BOUNDED: every send past the ceiling is still served, and
/// the group keeps the most recent messages in order.
#[tokio::test]
async fn the_recorded_downlinks_are_bounded_to_the_most_recent_messages() {
    let (router, engine) = router_with_engine();
    let group = seed_group(&router, DL_DR, DL_FREQ).await;
    schedule(&router, &group, SESSION_TIMEOUT_MAX).await;
    opened_ago(&engine, &group, Duration::from_secs(1));

    let sends = MAX_MULTICAST_DOWNLINK_LOG + 3;
    let mut ids: Vec<String> = Vec::new();
    for index in 0..sends {
        let (status, body) = send(
            &router,
            &group,
            json!({ "PayloadData": "QUJD", "WirelessMetadata": { "LoRaWAN": { "FPort": 1 } } }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "case {index}: a send past the record's ceiling must still be served, got \
             {status} {body}"
        );
        ids.push(body["MessageId"].as_str().unwrap_or_default().to_string());
    }

    let recorded: Vec<String> = recorded(&engine, &group)
        .into_iter()
        .map(|message| message.0)
        .collect();
    assert_eq!(
        recorded,
        ids[sends - MAX_MULTICAST_DOWNLINK_LOG..].to_vec(),
        "case \"past the ceiling\": the group must keep the most recent \
         {MAX_MULTICAST_DOWNLINK_LOG} downlinks in order, got {} entries",
        recorded.len()
    );
}

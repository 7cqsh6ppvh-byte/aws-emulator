// SPDX-License-Identifier: CC0-1.0

//! Probing a multicast group's readiness with `SendDataToMulticastGroup`, end to end over
//! HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with an
//! `http::Request` — so what is asserted is what an SDK client sees, not a handler return
//! value.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded request: what a
//! multicast downlink answers is decided by TWO independent questions about the addressed
//! group and nothing else — whether the account holds it at all (otherwise the not-found
//! refusal, carrying the group and its resource type, so the caller can tell this class apart
//! from the next) and, when it does, whether a session is open on it right now (otherwise the
//! current-state refusal naming the very state the group's own reader reports). A refused
//! downlink is a probe: it carries nothing out, so repeating it answers identically and leaves
//! the group's reported state, its reported session and its downlink record exactly as they
//! were.
//!
//! The cases vary which of the two questions fails and WHY — an id nothing minted, an id a
//! group once had and no longer does, a group with no session, a group whose session is
//! scheduled but not yet open, and a group whose session is open — and vary the payload and
//! the wireless metadata across those rows, because neither takes part in either question.
//!
//! The clock is driven rather than waited on: a session the service accepts must start at
//! least `MULTICAST_SESSION_MIN_LEAD` ahead, so a case that needs an OPEN session schedules one
//! the way a client does and then moves the stored start instant back to the instant the
//! handler compares the clock against. Nothing sleeps and nothing asserts on elapsed time.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE wire harness this crate's suites share, and the multicast seeding helpers from the
// group suite.
use super::destination_and_wireless_device_lifecycle::{call, error_code, is_uuid_shaped};
use super::multicast_group_lifecycle::{date_time_in, router_with_engine, seed_group, start_session};

/// The lifecycle tokens and the schedule window the service declares, so the suite asserts
/// what the implementation publishes rather than values copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    service_state, MULTICAST_GROUP_STATUS_IN_SESSION, MULTICAST_GROUP_STATUS_PENDING,
    MULTICAST_GROUP_STATUS_SESSION_WAITING, MULTICAST_SESSION_MIN_LEAD,
};

/// The channel every session here is scheduled on, and a session length: all inside the
/// published ranges of `DlDr` (0..15), `DlFreq` (100000000..1000000000) and `SessionTimeout`
/// (60..172800).
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const DL_DR: i64 = 11;
const DL_FREQ: i64 = 923_900_000;
const SESSION_TIMEOUT: i64 = 7_200;

/// AWS's sentence for an operation the addressed group's CURRENT lifecycle state does not
/// admit — AWS's own spelling of "sate" included — pinned here rather than read off the
/// service.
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
async fn probe(
    router: &MultiServiceRouter,
    group: &str,
    payload: &str,
    metadata: Value,
) -> (StatusCode, Value) {
    call(
        router,
        Method::POST,
        &format!("/multicast-groups/{group}/data"),
        Some(json!({ "PayloadData": payload, "WirelessMetadata": metadata })),
    )
    .await
}

/// What the group's two readers report right now: `GetMulticastGroup`'s whole body and
/// `GetMulticastGroupSession`'s, or `None` for an id neither resolves.
async fn reported(router: &MultiServiceRouter, group: &str) -> Option<(Value, Value)> {
    let (group_status, fetched) = call(
        router,
        Method::GET,
        &format!("/multicast-groups/{group}"),
        None,
    )
    .await;
    if group_status == StatusCode::NOT_FOUND {
        return None;
    }
    assert_eq!(
        group_status,
        StatusCode::OK,
        "reading group {group}: expected 200 or 404, got {group_status} {fetched}"
    );
    let (session_status, session) = call(
        router,
        Method::GET,
        &format!("/multicast-groups/{group}/session"),
        None,
    )
    .await;
    assert_eq!(
        session_status,
        StatusCode::OK,
        "reading the session of {group}: expected 200, got {session_status} {session}"
    );
    Some((fetched, session))
}

/// Schedule a session on `group` the way a client does — inside the published window — and
/// leave it waiting for its start time.
async fn schedule(router: &MultiServiceRouter, group: &str) {
    let (status, body) = start_session(
        router,
        group,
        json!({
            "DlDr": DL_DR,
            "DlFreq": DL_FREQ,
            "SessionStartTime": date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(900)),
            "SessionTimeout": SESSION_TIMEOUT,
        }),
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
/// at least [`MULTICAST_SESSION_MIN_LEAD`] ahead, so the session a case needs OPEN is scheduled
/// over the wire and then re-based here against the clock the handler reads. No case waits for
/// the clock.
fn opened_ago(engine: &Arc<engine::InMemoryEngine>, group: &str, elapsed: Duration) {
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

/// How many downlinks `group` has on record, and `None` for an id the store does not hold.
fn recorded_count(engine: &Arc<engine::InMemoryEngine>, group: &str) -> Option<usize> {
    let state = service_state(&**engine).expect("the iotwireless store");
    let store = state.lock();
    store
        .multicast_groups
        .get(group)
        .map(|held| held.sent_multicast_downlinks().len())
}

/// Which of the two questions the probe asks fails for this row, and the answer that follows.
enum Expected {
    /// The account does not hold the addressed group at all.
    NotFound,
    /// It holds it, but no session is open: the refusal names this lifecycle state.
    StateRefused(&'static str),
    /// A session is open, so the downlink is served.
    Served,
}

/// One row: how the group is brought into the state under test, and what a probe must answer.
struct ProbeCase {
    case: &'static str,
    /// Whether a session is scheduled on the group first.
    schedule: bool,
    /// How long ago that session opened, where the row moves it there.
    opened_ago: Option<Duration>,
    /// Whether the group is deleted before the probe.
    delete: bool,
    /// Whether the probe addresses an id this service never minted for a group.
    unheld_id: Option<&'static str>,
    /// The frame the probe carries, which takes part in neither question.
    payload: &'static str,
    metadata: Value,
    expected: Expected,
}

fn probe_cases() -> Vec<ProbeCase> {
    vec![
        ProbeCase {
            // A uuid in the minted form that names no group: resolvable in form, held by
            // nobody.
            case: "an id nothing minted",
            schedule: false,
            opened_ago: None,
            delete: false,
            unheld_id: Some("00000000-0000-4000-8000-0000000000bb"),
            payload: "3q2+7w==",
            metadata: json!({ "LoRaWAN": { "FPort": 42 } }),
            expected: Expected::NotFound,
        },
        ProbeCase {
            case: "a group that carried a session and has been deleted",
            schedule: true,
            opened_ago: Some(Duration::from_secs(1)),
            delete: true,
            unheld_id: None,
            payload: "",
            metadata: json!({}),
            expected: Expected::NotFound,
        },
        ProbeCase {
            case: "a held group with no session at all",
            schedule: false,
            opened_ago: None,
            delete: false,
            unheld_id: None,
            payload: "QUJD",
            metadata: json!({ "LoRaWAN": {} }),
            expected: Expected::StateRefused(MULTICAST_GROUP_STATUS_PENDING),
        },
        ProbeCase {
            case: "a session scheduled but not yet open",
            schedule: true,
            opened_ago: None,
            delete: false,
            unheld_id: None,
            payload: "QQ==",
            metadata: json!({ "LoRaWAN": { "FPort": 1 } }),
            expected: Expected::StateRefused(MULTICAST_GROUP_STATUS_SESSION_WAITING),
        },
        ProbeCase {
            case: "a session that has closed again",
            schedule: true,
            opened_ago: Some(Duration::from_secs(SESSION_TIMEOUT as u64 + 60)),
            delete: false,
            unheld_id: None,
            payload: "QUJDRA==",
            metadata: json!({ "LoRaWAN": { "FPort": 223 } }),
            expected: Expected::StateRefused(MULTICAST_GROUP_STATUS_PENDING),
        },
        ProbeCase {
            case: "a session that is open",
            schedule: true,
            opened_ago: Some(Duration::from_secs(5)),
            delete: false,
            unheld_id: None,
            payload: "3q2+7w==",
            metadata: json!({ "LoRaWAN": { "FPort": 42 } }),
            expected: Expected::Served,
        },
    ]
}

/// The probe's answer follows from the two questions alone, names the state the group's own
/// reader reports, and — when it refuses — changes nothing a later caller sees.
#[tokio::test]
async fn a_downlink_probe_reports_the_groups_readiness_without_changing_it() {
    let (router, engine) = router_with_engine();

    for case in probe_cases() {
        let name = case.case;
        let seeded = seed_group(&router, DL_DR, DL_FREQ).await;
        if case.schedule {
            schedule(&router, &seeded).await;
        }
        if let Some(elapsed) = case.opened_ago {
            opened_ago(&engine, &seeded, elapsed);
        }
        if case.delete {
            let (status, body) = call(
                &router,
                Method::DELETE,
                &format!("/multicast-groups/{seeded}"),
                None,
            )
            .await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {name:?}: deleting the group must answer 204, got {status} {body}"
            );
        }
        let id = match case.unheld_id {
            Some(unheld) => unheld.to_string(),
            None => seeded,
        };

        let before_readers = reported(&router, &id).await;
        let before_record = recorded_count(&engine, &id);

        // The SAME probe twice: a refusal carries nothing out, so the second answer must be the
        // first, and a served send must mint its own message id each time.
        let mut answers: Vec<(StatusCode, Value)> = Vec::new();
        for attempt in 0..2 {
            let (status, body) = probe(&router, &id, case.payload, case.metadata.clone()).await;
            match case.expected {
                Expected::NotFound => {
                    assert_eq!(
                        status,
                        StatusCode::NOT_FOUND,
                        "case {name:?} attempt {attempt}: expected 404 for {id}, got \
                         {status} {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "ResourceNotFoundException",
                        "case {name:?} attempt {attempt}: expected ResourceNotFoundException, \
                         got {body}"
                    );
                    assert_eq!(
                        body["Message"].as_str(),
                        Some(not_found_message(&id).as_str()),
                        "case {name:?} attempt {attempt}: expected the not-found sentence, got \
                         {:?}",
                        body["Message"]
                    );
                    assert_eq!(
                        (body["ResourceId"].as_str(), body["ResourceType"].as_str()),
                        (Some(id.as_str()), Some("MulticastGroup")),
                        "case {name:?} attempt {attempt}: expected the refusal to carry the \
                         group and its resource type, got {body}"
                    );
                }
                Expected::StateRefused(state) => {
                    assert_eq!(
                        status,
                        StatusCode::BAD_REQUEST,
                        "case {name:?} attempt {attempt}: expected 400 with no session open, \
                         got {status} {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "ValidationException",
                        "case {name:?} attempt {attempt}: expected ValidationException, got \
                         {body}"
                    );
                    assert_eq!(
                        body["Message"].as_str(),
                        Some(state_refusal(&id, state).as_str()),
                        "case {name:?} attempt {attempt}: expected the current-state sentence, \
                         got {:?}",
                        body["Message"]
                    );
                    // The refusal names the state the group's own reader reports, so the two
                    // reads of one group cannot disagree.
                    let (fetched, _) = before_readers.clone().expect("a held group");
                    assert_eq!(
                        fetched["Status"].as_str(),
                        Some(state),
                        "case {name:?} attempt {attempt}: the group's reader must report the \
                         state the refusal names, got {:?}",
                        fetched["Status"]
                    );
                }
                Expected::Served => {
                    assert_eq!(
                        status,
                        StatusCode::CREATED,
                        "case {name:?} attempt {attempt}: expected 201 while the session is \
                         open, got {status} {body}"
                    );
                    let message_id = body["MessageId"].as_str().unwrap_or_default();
                    assert!(
                        is_uuid_shaped(message_id),
                        "case {name:?} attempt {attempt}: expected a minted MessageId, got {:?}",
                        body["MessageId"]
                    );
                    let (fetched, _) = before_readers.clone().expect("a held group");
                    assert_eq!(
                        fetched["Status"].as_str(),
                        Some(MULTICAST_GROUP_STATUS_IN_SESSION),
                        "case {name:?} attempt {attempt}: a served downlink must be the \
                         in-session state, got {:?}",
                        fetched["Status"]
                    );
                }
            }
            answers.push((status, body));
        }

        match case.expected {
            Expected::Served => {
                assert_ne!(
                    answers[0].1["MessageId"], answers[1].1["MessageId"],
                    "case {name:?}: every served send must answer with its own MessageId, got \
                     {:?} twice",
                    answers[0].1["MessageId"]
                );
                assert_eq!(
                    recorded_count(&engine, &id),
                    before_record.map(|held| held + 2),
                    "case {name:?}: the two served sends must both be on record, before \
                     {before_record:?}"
                );
            }
            _ => {
                assert_eq!(
                    answers[0], answers[1],
                    "case {name:?}: repeating a refused probe must answer identically, got \
                     {:?} then {:?}",
                    answers[0], answers[1]
                );
                assert_eq!(
                    recorded_count(&engine, &id),
                    before_record,
                    "case {name:?}: a refused probe must record nothing"
                );
            }
        }

        assert_eq!(
            reported(&router, &id).await,
            before_readers,
            "case {name:?}: probing must leave both of the group's readers answering exactly \
             what they answered before it"
        );
    }
}

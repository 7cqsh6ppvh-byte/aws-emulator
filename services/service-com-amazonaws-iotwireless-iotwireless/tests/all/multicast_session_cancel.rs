// SPDX-License-Identifier: CC0-1.0

//! `CancelMulticastGroupSession`: the session a multicast group holds, dropped, end to end
//! over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with an
//! `http::Request` — so what is asserted is what an SDK client sees, not a handler return
//! value.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded request: a
//! cancel drops WHATEVER session the addressed group holds, whichever point of the session's
//! own lifecycle the group is at, and leaves that group in the state a group with no session
//! is in — the no-session lifecycle status, its own downlink channel reported again and none
//! of the schedule's members — answering the modelled 204 with no body. It is therefore
//! idempotent (the state it asks for is the state a group that never scheduled one is in),
//! it leaves the group itself in place and schedulable again, and it is a write to that ONE
//! group: a session another group holds stands.
//!
//! The rows span the points a group can be at when the cancel arrives: no session ever
//! scheduled, one scheduled and waiting for its start instant, one just opened, one well
//! into the longest published length, and one the clock has already closed — across both
//! ends of the published `SessionTimeout` range and group channels at both ends of the
//! published `DlDr`/`DlFreq` ranges, so a reported channel can only have come from the group
//! the request addressed. Every row is then cancelled a second time, which is the
//! already-cancelled point of that same span.
//!
//! The clock is driven rather than waited on: the service accepts a `SessionStartTime` only
//! at least `MULTICAST_SESSION_MIN_LEAD` ahead, so a row that needs an OPEN or already
//! CLOSED session schedules one the way a client does and then moves the stored start
//! instant, which is the same instant the handler compares the clock against. Nothing sleeps
//! and nothing asserts on elapsed time.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::StatusCode;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire calls this crate's suites already share — the group suite's seeding, reader,
// start and cancel helpers — and the clock re-basing helper from the downlink suite, the one
// step of the session lifecycle a client cannot drive. Nothing here re-writes a call another
// suite already makes.
use super::multicast_group_downlink::opened_ago;
use super::multicast_group_lifecycle::{
    cancel_session, date_time_in, get_group, get_session, router_with_engine, seed_group,
    start_session,
};

/// The lifecycle tokens and the schedule window the service declares, so the suite asserts
/// what the implementation publishes rather than values copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    service_state, MULTICAST_GROUP_STATUS_IN_SESSION, MULTICAST_GROUP_STATUS_PENDING,
    MULTICAST_GROUP_STATUS_SESSION_WAITING, MULTICAST_SESSION_CLEARED_START_TIME_SECS,
    MULTICAST_SESSION_CLEARED_TIMEOUT, MULTICAST_SESSION_MIN_LEAD,
};

/// `LoRaWANMulticastSession$SessionTimeout`'s published range, in seconds.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SESSION_TIMEOUT_MIN: i64 = 60;
const SESSION_TIMEOUT_MAX: i64 = 172_800;

/// `DefaultSessionParametersMulticast`'s published ranges, which the group's own channel and
/// the session's channel both live in.
/// Source: `smithy_query(query="shape", shape="DefaultSessionParametersMulticast")`.
const DL_DR_MIN: i64 = 0;
const DL_DR_MAX: i64 = 15;
const DL_FREQ_MIN: i64 = 100_000_000;
const DL_FREQ_MAX: i64 = 1_000_000_000;

/// The schedule's own members: the ones the session read answers from the group's session
/// SLOT, so a group no start was ever accepted for reports none of them while one a cancel
/// emptied reports them CLEARED.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SCHEDULE_MEMBERS: &[&str] = &["SessionStartTime", "SessionTimeout", "PingSlotPeriod"];

/// `GetMulticastGroup`'s whole answer for `group`, which must be a 200 throughout: a cancel
/// drops the group's SESSION, never the group.
async fn read_group(router: &MultiServiceRouter, case: &str, group: &str) -> Value {
    let (status, fetched) = get_group(router, group).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: reading group {group} expected 200, got {status} {fetched}"
    );
    fetched
}

/// `GetMulticastGroupSession`'s `LoRaWAN` block for `group`.
async fn read_session(router: &MultiServiceRouter, case: &str, group: &str) -> Value {
    let (status, fetched) = get_session(router, group).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: reading the session of {group} expected 200, got {status} {fetched}"
    );
    fetched["LoRaWAN"].clone()
}

/// The start instant of the session the STORE holds for `group`, and `None` where it holds
/// none: the backing the two reads above report from, so an emptied slot is asserted on the
/// state itself and not only on what a reader rendered.
fn stored_session_start(
    engine: &Arc<engine::InMemoryEngine>,
    group: &str,
) -> Option<SystemTime> {
    let state = service_state(&**engine).expect("the iotwireless store");
    let store = state.lock();
    store
        .multicast_groups
        .get(group)
        .expect("a stored group")
        .session
        .as_ref()
        .map(|session| session.start_time)
}

/// One point of the session lifecycle a cancel can arrive at.
struct CancelCase {
    case: &'static str,
    /// The group's OWN downlink channel, which it must report again once emptied.
    own_channel: (i64, i64),
    /// Whether a session is scheduled first, and for how many seconds.
    schedule: Option<i64>,
    /// Where the scheduled session's start instant is moved to, as an offset from now:
    /// negative values (an instant in the past) open it, further back than its timeout close
    /// it again.
    opened_ago: Option<Duration>,
    /// The lifecycle status the group must report BEFORE the cancel, so each row is asserted
    /// to have set up the state it claims.
    status_before: &'static str,
    /// Whether the group holds a session record before the cancel.
    holds_session: bool,
}

fn cancel_cases() -> Vec<CancelCase> {
    vec![
        CancelCase {
            case: "no session was ever scheduled",
            own_channel: (DL_DR_MIN, DL_FREQ_MIN),
            schedule: None,
            opened_ago: None,
            status_before: MULTICAST_GROUP_STATUS_PENDING,
            holds_session: false,
        },
        CancelCase {
            case: "the shortest session, waiting for its start instant",
            own_channel: (9, 925_100_000),
            schedule: Some(SESSION_TIMEOUT_MIN),
            opened_ago: None,
            status_before: MULTICAST_GROUP_STATUS_SESSION_WAITING,
            holds_session: true,
        },
        CancelCase {
            case: "the longest session, waiting for its start instant",
            own_channel: (DL_DR_MAX, DL_FREQ_MAX),
            schedule: Some(SESSION_TIMEOUT_MAX),
            opened_ago: None,
            status_before: MULTICAST_GROUP_STATUS_SESSION_WAITING,
            holds_session: true,
        },
        CancelCase {
            case: "a session that is open right now",
            own_channel: (DL_DR_MAX, DL_FREQ_MIN),
            schedule: Some(SESSION_TIMEOUT_MAX),
            opened_ago: Some(Duration::from_secs(1)),
            status_before: MULTICAST_GROUP_STATUS_IN_SESSION,
            holds_session: true,
        },
        CancelCase {
            // Deep into the longest published session rather than within a second of its
            // close: the row is about an open session the clock has carried a long way, so it
            // keeps a generous margin before the instant that status would change on its own.
            case: "a session well into the longest published length",
            own_channel: (DL_DR_MIN, DL_FREQ_MAX),
            schedule: Some(SESSION_TIMEOUT_MAX),
            opened_ago: Some(Duration::from_secs(SESSION_TIMEOUT_MAX as u64 - 3_600)),
            status_before: MULTICAST_GROUP_STATUS_IN_SESSION,
            holds_session: true,
        },
        CancelCase {
            case: "a session the clock has already closed",
            own_channel: (1, DL_FREQ_MIN + 1),
            schedule: Some(SESSION_TIMEOUT_MIN),
            opened_ago: Some(Duration::from_secs(SESSION_TIMEOUT_MIN as u64 + 1)),
            status_before: MULTICAST_GROUP_STATUS_PENDING,
            holds_session: true,
        },
    ]
}

/// A cancel drops whatever session the group holds, at every point of the session lifecycle,
/// and leaves the group in the state a group with no session is in — twice over, because the
/// state a cancel asks for is the state a group that never scheduled one is in.
#[tokio::test]
async fn a_cancel_drops_whatever_session_the_group_holds() {
    let (router, engine) = router_with_engine();

    for case in cancel_cases() {
        let name = case.case;
        let (dl_dr, dl_freq) = case.own_channel;
        let group = seed_group(&router, dl_dr, dl_freq).await;

        if let Some(timeout) = case.schedule {
            // The session's channel differs from the group's own, so a channel reported
            // after the cancel can only have come from the group itself.
            let (status, body) = start_session(
                &router,
                &group,
                json!({
                    "DlDr": if dl_dr == DL_DR_MAX { DL_DR_MIN } else { DL_DR_MAX },
                    "DlFreq": if dl_freq == DL_FREQ_MAX { DL_FREQ_MIN } else { DL_FREQ_MAX },
                    "SessionStartTime": date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(600)),
                    "SessionTimeout": timeout,
                }),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {name:?}: scheduling a {timeout}s session expected 204, got {status} {body}"
            );
        }
        if let Some(elapsed) = case.opened_ago {
            opened_ago(&engine, &group, elapsed);
        }

        // The row set up the point of the lifecycle it claims.
        let before = read_group(&router, name, &group).await;
        assert_eq!(
            before["Status"].as_str(),
            Some(case.status_before),
            "case {name:?}: expected the group to report {:?} before the cancel, got {:?}",
            case.status_before,
            before["Status"]
        );
        assert_eq!(
            stored_session_start(&engine, &group).is_some(),
            case.holds_session,
            "case {name:?}: expected the store to hold a session = {}, got {:?}",
            case.holds_session,
            stored_session_start(&engine, &group)
        );

        for attempt in ["the first cancel", "a second cancel"] {
            let (status, body) = cancel_session(&router, &group).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {name:?} ({attempt}): expected 204, got {status} {body}"
            );
            assert!(
                body == Value::Null || body.as_object().is_some_and(serde_json::Map::is_empty),
                "case {name:?} ({attempt}): the modelled output carries no member, so the \
                 answer must carry none, got {body}"
            );

            // The slot the two readers report from is empty, so neither can report a
            // schedule.
            assert_eq!(
                stored_session_start(&engine, &group),
                None,
                "case {name:?} ({attempt}): expected the store to hold no session, got {:?}",
                stored_session_start(&engine, &group)
            );

            let fetched = read_group(&router, name, &group).await;
            assert_eq!(
                fetched["Status"].as_str(),
                Some(MULTICAST_GROUP_STATUS_PENDING),
                "case {name:?} ({attempt}): expected the group to report {:?}, got {:?}",
                MULTICAST_GROUP_STATUS_PENDING,
                fetched["Status"]
            );
            assert_eq!(
                fetched["LoRaWAN"]["DefaultSessionParameters"],
                json!({ "DlDr": dl_dr, "DlFreq": dl_freq }),
                "case {name:?} ({attempt}): expected the group's own channel back, got {:?}",
                fetched["LoRaWAN"]["DefaultSessionParameters"]
            );
            // The cancel drops the group's SESSION, never the group: its identity and the
            // members its create stored are the ones it had before.
            for member in ["Id", "Arn", "Name", "CreatedAt"] {
                assert_eq!(
                    fetched[member], before[member],
                    "case {name:?} ({attempt}): expected {member} untouched at {:?}, got {:?}",
                    before[member], fetched[member]
                );
            }

            let session = read_session(&router, name, &group).await;
            assert_eq!(
                (session["DlDr"].clone(), session["DlFreq"].clone()),
                (json!(dl_dr), json!(dl_freq)),
                "case {name:?} ({attempt}): expected the session reader to report the \
                 group's own channel, got {session}"
            );
            if case.holds_session {
                // The slot the accepted start created outlives the session in it: the read
                // answers from it CLEARED rather than reporting no schedule at all.
                assert_eq!(
                    session["SessionTimeout"],
                    json!(MULTICAST_SESSION_CLEARED_TIMEOUT),
                    "case {name:?} ({attempt}): expected the cleared session length, got \
                     {session}"
                );
                assert_eq!(
                    session["SessionStartTime"].as_str(),
                    aws_smithy_types::DateTime::from_secs(
                        MULTICAST_SESSION_CLEARED_START_TIME_SECS
                    )
                    .fmt(aws_smithy_types::date_time::Format::DateTime)
                    .ok()
                    .as_deref(),
                    "case {name:?} ({attempt}): expected the cleared start instant, got \
                     {session}"
                );
                assert!(
                    session.get("PingSlotPeriod").is_none(),
                    "case {name:?} ({attempt}): a cleared slot has no ping slot to report, \
                     got {session}"
                );
            } else {
                // No start was ever accepted for this group, so it has no slot to clear and
                // the read reports the channel alone.
                for member in SCHEDULE_MEMBERS {
                    assert!(
                        session.get(member).is_none(),
                        "case {name:?} ({attempt}): expected no {member} to report, got \
                         {session}"
                    );
                }
            }
        }
    }
}

/// A cancel is a write to the ONE group it addresses: every session another group holds
/// stands, whichever point of its own lifecycle that group is at.
#[tokio::test]
async fn a_cancel_leaves_every_other_groups_session_standing() {
    let (router, engine) = router_with_engine();

    // (case, the session length, how long ago its session opened — `None` leaves it waiting)
    let bystanders: Vec<(&str, i64, Option<Duration>)> = vec![
        ("a bystander waiting for its start instant", SESSION_TIMEOUT_MIN, None),
        ("a bystander whose session is open", SESSION_TIMEOUT_MAX, Some(Duration::from_secs(1))),
        (
            "a bystander whose longest session is waiting",
            SESSION_TIMEOUT_MAX,
            None,
        ),
    ];

    let addressed = seed_group(&router, 9, 925_100_000).await;
    let mut seeded: Vec<(&str, String, &'static str)> = Vec::new();
    for (case, timeout, opened) in bystanders {
        let group = seed_group(&router, 9, 925_100_000).await;
        let (status, body) = start_session(
            &router,
            &group,
            json!({
                "DlDr": 8,
                "DlFreq": 923_300_000_i64,
                "SessionStartTime": date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(600)),
                "SessionTimeout": timeout,
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: scheduling its session expected 204, got {status} {body}"
        );
        let expected_status = match opened {
            Some(elapsed) => {
                opened_ago(&engine, &group, elapsed);
                MULTICAST_GROUP_STATUS_IN_SESSION
            }
            None => MULTICAST_GROUP_STATUS_SESSION_WAITING,
        };
        seeded.push((case, group, expected_status));
    }

    // The addressed group holds a session of its own, so the cancel has something to drop.
    let (status, body) = start_session(
        &router,
        &addressed,
        json!({
            "DlDr": 8,
            "DlFreq": 923_300_000_i64,
            "SessionStartTime": date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(600)),
            "SessionTimeout": SESSION_TIMEOUT_MIN,
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "scheduling the addressed group's session: expected 204, got {status} {body}"
    );

    let before: Vec<Value> = {
        let mut reads = Vec::new();
        for (case, group, _) in &seeded {
            reads.push(read_session(&router, case, group).await);
        }
        reads
    };

    let (status, body) = cancel_session(&router, &addressed).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "cancelling the addressed group's session: expected 204, got {status} {body}"
    );
    assert_eq!(
        stored_session_start(&engine, &addressed),
        None,
        "the addressed group must hold no session after the cancel, got {:?}",
        stored_session_start(&engine, &addressed)
    );

    for (index, (case, group, expected_status)) in seeded.iter().enumerate() {
        assert!(
            stored_session_start(&engine, group).is_some(),
            "case {case:?}: the store must still hold its session"
        );
        let session = read_session(&router, case, group).await;
        assert_eq!(
            session, before[index],
            "case {case:?}: expected the session unchanged at {:?}, got {session}",
            before[index]
        );
        let fetched = read_group(&router, case, group).await;
        assert_eq!(
            fetched["Status"].as_str(),
            Some(*expected_status),
            "case {case:?}: expected it to stay at {expected_status:?}, got {:?}",
            fetched["Status"]
        );
    }
}

/// A cancelled group is schedulable again: the state a cancel leaves is the state a group
/// that never scheduled a session is in, so a fresh start is accepted and reported, and over
/// several rounds the group reports the LATEST session rather than anything a cancelled one
/// left behind.
#[tokio::test]
async fn a_cancelled_group_can_be_scheduled_again() {
    let (router, engine) = router_with_engine();
    let group = seed_group(&router, 9, 925_100_000).await;

    // (case, the session plan the round schedules) — each round's plan differs from the one
    // before it, so a reported value can only have come from the round that scheduled it.
    let rounds: Vec<(&str, i64, i64, i64)> = vec![
        ("the first round", DL_DR_MIN, DL_FREQ_MIN, SESSION_TIMEOUT_MIN),
        ("a round after a cancel", DL_DR_MAX, DL_FREQ_MAX, SESSION_TIMEOUT_MAX),
        ("a third round", 8, 923_300_000, 1_024),
    ];

    for (case, dl_dr, dl_freq, timeout) in rounds {
        let start_time = date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(600));
        let (status, body) = start_session(
            &router,
            &group,
            json!({
                "DlDr": dl_dr,
                "DlFreq": dl_freq,
                "SessionStartTime": start_time.clone(),
                "SessionTimeout": timeout,
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: scheduling after a cancel expected 204, got {status} {body}"
        );

        let session = read_session(&router, case, &group).await;
        assert_eq!(
            session,
            json!({
                "DlDr": dl_dr,
                "DlFreq": dl_freq,
                "SessionStartTime": start_time,
                "SessionTimeout": timeout,
            }),
            "case {case:?}: expected the round's own session reported back, got {session}"
        );
        let fetched = read_group(&router, case, &group).await;
        assert_eq!(
            fetched["Status"].as_str(),
            Some(MULTICAST_GROUP_STATUS_SESSION_WAITING),
            "case {case:?}: expected the group to report a session waiting, got {:?}",
            fetched["Status"]
        );

        let (status, body) = cancel_session(&router, &group).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: cancelling expected 204, got {status} {body}"
        );
        assert_eq!(
            stored_session_start(&engine, &group),
            None,
            "case {case:?}: expected the store to hold no session after the cancel, got {:?}",
            stored_session_start(&engine, &group)
        );
    }
}

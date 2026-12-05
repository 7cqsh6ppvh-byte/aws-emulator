// SPDX-License-Identifier: CC0-1.0

//! The session SLOT a multicast group holds, read back through
//! `GetMulticastGroupSession` end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rule under test, asserted over a SET of groups and plans rather than one recorded
//! request: the schedule members of the session read (`SessionStartTime`, `SessionTimeout`)
//! are answered from the session SLOT, which only an accepted `StartMulticastGroupSession`
//! creates — so a group no start has been accepted for reports no schedule at all, a group
//! whose session stands reports that accepted plan's own instant and length, and a group
//! whose session a cancel ended keeps the slot and reports it CLEARED: no instant and the
//! shortest session the model admits, with the channel back on the group's own plan. A
//! later accepted start fills the same slot again with its own plan.
//!
//! The cases vary what the rule generalises over: the group's own channel and the session
//! plan's channel across both ends of the published `DlDr`/`DlFreq` ranges, the session
//! length at both ends of the published `SessionTimeout` range, the presence of the class-B
//! `PingSlotPeriod`, and the start instant's lead inside the published schedule window.
//!
//! The clock is never waited on: every session is scheduled ahead of its own start instant,
//! the way a client does, and nothing here asserts on elapsed time.

use std::time::Duration;

use http::StatusCode;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire calls this crate's suites already share.
use super::multicast_group_lifecycle::{
    cancel_session, date_time_in, get_group, get_session, router_with_engine, seed_group,
    start_session,
};

/// What a CLEARED slot reports in place of a schedule, and the schedule window's floor — the
/// values the service publishes, so the suite asserts what it declares.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    MULTICAST_SESSION_CLEARED_START_TIME_SECS, MULTICAST_SESSION_CLEARED_TIMEOUT,
    MULTICAST_SESSION_MIN_LEAD,
};

/// `LoRaWANMulticastSession`'s published ranges.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const DL_DR_MIN: i64 = 0;
const DL_DR_MAX: i64 = 15;
const DL_FREQ_MIN: i64 = 100_000_000;
const DL_FREQ_MAX: i64 = 1_000_000_000;
const SESSION_TIMEOUT_MIN: i64 = 60;
const SESSION_TIMEOUT_MAX: i64 = 172_800;
const PING_SLOT_PERIOD_MIN: i64 = 32;

/// The schedule's own members, the ones the slot answers.
/// Source: the same shape.
const SCHEDULE_MEMBERS: &[&str] = &["SessionStartTime", "SessionTimeout", "PingSlotPeriod"];

/// The cleared instant as it goes on the wire: the `@timestampFormat("date-time")` rendering
/// of the instant the service publishes for a cleared slot.
fn cleared_start_time() -> String {
    aws_smithy_types::DateTime::from_secs(MULTICAST_SESSION_CLEARED_START_TIME_SECS)
        .fmt(aws_smithy_types::date_time::Format::DateTime)
        .expect("a representable instant")
}

/// The session read's `LoRaWAN` block for `id`, which must be a 200 throughout.
async fn session_block(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = get_session(router, id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: the session read expected 200, got {status} {body}"
    );
    body["LoRaWAN"].clone()
}

/// The channel the GROUP reader reports for `id`.
async fn group_channel(router: &MultiServiceRouter, case: &str, id: &str) -> (Value, Value) {
    let (status, body) = get_group(router, id).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: reading the group expected 200, got {status} {body}"
    );
    let parameters = &body["LoRaWAN"]["DefaultSessionParameters"];
    (parameters["DlDr"].clone(), parameters["DlFreq"].clone())
}

/// One row: the group's own channel, and the session plan an accepted start carries.
struct SlotCase {
    case: &'static str,
    own_channel: (i64, i64),
    /// The plan, without its `SessionStartTime` — the lead below supplies that.
    plan: Value,
    /// How far ahead of now the session is scheduled to open, inside the published window.
    lead: Duration,
}

fn slot_cases() -> Vec<SlotCase> {
    vec![
        SlotCase {
            case: "the shortest session, a channel at the floor of its ranges",
            own_channel: (DL_DR_MAX, DL_FREQ_MAX),
            plan: json!({
                "DlDr": DL_DR_MIN,
                "DlFreq": DL_FREQ_MIN,
                "SessionTimeout": SESSION_TIMEOUT_MIN,
            }),
            lead: MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(60),
        },
        SlotCase {
            case: "the longest session, a channel at the ceiling of its ranges",
            own_channel: (DL_DR_MIN, DL_FREQ_MIN),
            plan: json!({
                "DlDr": DL_DR_MAX,
                "DlFreq": DL_FREQ_MAX,
                "SessionTimeout": SESSION_TIMEOUT_MAX,
            }),
            lead: MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(12 * 60 * 60),
        },
        SlotCase {
            case: "a class-B session, which carries a ping slot",
            own_channel: (9, 923_300_000),
            plan: json!({
                "DlDr": 11,
                "DlFreq": 923_900_000_i64,
                "SessionTimeout": 7_200,
                "PingSlotPeriod": PING_SLOT_PERIOD_MIN,
            }),
            lead: MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(45 * 60),
        },
        SlotCase {
            case: "a session whose channel equals the group's own plan",
            own_channel: (8, 925_100_000),
            plan: json!({
                "DlDr": 8,
                "DlFreq": 925_100_000_i64,
                "SessionTimeout": 64,
            }),
            lead: MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(10 * 60),
        },
    ]
}

/// The three states of one group's session slot, in the order a client drives them: no slot,
/// a standing session, and the slot a cancel cleared — then a second start, which fills the
/// same slot again.
#[tokio::test]
async fn the_session_read_answers_from_the_slot_an_accepted_start_creates() {
    let (router, _engine) = router_with_engine();

    for row in slot_cases() {
        let case = row.case;
        let (own_dl_dr, own_dl_freq) = row.own_channel;
        let id = seed_group(&router, own_dl_dr, own_dl_freq).await;

        // 1. No start has been accepted, so there is no slot and no schedule to report.
        let fresh = session_block(&router, case, &id).await;
        for member in SCHEDULE_MEMBERS {
            assert!(
                fresh.get(member).is_none(),
                "case {case:?} (no start accepted yet): expected no {member}, got {fresh}"
            );
        }

        // 2. An accepted start fills the slot, and the read answers that plan.
        let start_time = date_time_in(row.lead);
        let mut lorawan = row.plan.clone();
        lorawan["SessionStartTime"] = json!(start_time.clone());
        let (status, body) = start_session(&router, &id, lorawan).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: scheduling the session expected 204, got {status} {body}"
        );
        let standing = session_block(&router, case, &id).await;
        assert_eq!(
            standing["SessionStartTime"].as_str(),
            Some(start_time.as_str()),
            "case {case:?}: expected the accepted start instant, got {standing}"
        );
        assert_eq!(
            standing["SessionTimeout"],
            row.plan["SessionTimeout"],
            "case {case:?}: expected the accepted session length, got {standing}"
        );
        assert_eq!(
            standing.get("PingSlotPeriod").unwrap_or(&Value::Null),
            row.plan.get("PingSlotPeriod").unwrap_or(&Value::Null),
            "case {case:?}: PingSlotPeriod is reported exactly where the plan carries one, \
             got {standing}"
        );
        assert_eq!(
            (standing["DlDr"].clone(), standing["DlFreq"].clone()),
            (row.plan["DlDr"].clone(), row.plan["DlFreq"].clone()),
            "case {case:?}: a standing session's channel is the accepted plan's, got \
             {standing}"
        );

        // 3. A cancel ends the session but keeps the slot: the schedule goes out CLEARED and
        // the channel is the group's own again — the very channel its own reader reports.
        let (status, body) = cancel_session(&router, &id).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: cancelling expected 204, got {status} {body}"
        );
        let cleared = session_block(&router, case, &id).await;
        assert_eq!(
            cleared["SessionStartTime"].as_str(),
            Some(cleared_start_time().as_str()),
            "case {case:?}: expected the cleared start instant, got {cleared}"
        );
        assert_eq!(
            cleared["SessionTimeout"],
            json!(MULTICAST_SESSION_CLEARED_TIMEOUT),
            "case {case:?}: expected the cleared session length, got {cleared}"
        );
        assert!(
            cleared.get("PingSlotPeriod").is_none(),
            "case {case:?}: a cleared slot has no ping slot to report, got {cleared}"
        );
        let (reported_dl_dr, reported_dl_freq) = group_channel(&router, case, &id).await;
        assert_eq!(
            (cleared["DlDr"].clone(), cleared["DlFreq"].clone()),
            (reported_dl_dr.clone(), reported_dl_freq.clone()),
            "case {case:?}: a cleared slot reports the channel the group's own reader \
             reports, expected ({reported_dl_dr}, {reported_dl_freq}), got {cleared}"
        );
        assert_eq!(
            (cleared["DlDr"].clone(), cleared["DlFreq"].clone()),
            (json!(own_dl_dr), json!(own_dl_freq)),
            "case {case:?}: that channel is the group's own plan, got {cleared}"
        );

        // 4. A second start fills the same slot with its own plan, so the cleared values are
        // a state of the slot rather than anything the group is stuck with.
        let second_start = date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(900));
        let (status, body) = start_session(
            &router,
            &id,
            json!({
                "DlDr": row.plan["DlDr"].clone(),
                "DlFreq": row.plan["DlFreq"].clone(),
                "SessionStartTime": second_start.clone(),
                "SessionTimeout": SESSION_TIMEOUT_MIN,
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: the second start expected 204, got {status} {body}"
        );
        let refilled = session_block(&router, case, &id).await;
        assert_eq!(
            (
                refilled["SessionStartTime"].as_str(),
                refilled["SessionTimeout"].clone()
            ),
            (Some(second_start.as_str()), json!(SESSION_TIMEOUT_MIN)),
            "case {case:?}: the second start's plan must be what the slot reports, got \
             {refilled}"
        );
    }
}

/// A cancel on a group no start was ever accepted for creates nothing: it is accepted, and
/// the read still answers the channel alone — so the cleared schedule is reported only where
/// a session really was accepted and ended.
#[tokio::test]
async fn a_cancel_on_a_group_that_never_ran_a_session_leaves_no_slot() {
    let (router, _engine) = router_with_engine();

    // (case, the group's own channel) — the rows differ in the channel, which the rule does
    // not turn on, so a schedule appearing in any of them would be the defect.
    let cases: Vec<(&str, (i64, i64))> = vec![
        ("a group at the floor of the channel ranges", (DL_DR_MIN, DL_FREQ_MIN)),
        ("a group at the ceiling of the channel ranges", (DL_DR_MAX, DL_FREQ_MAX)),
        ("a group on the US915 class-C channel", (9, 923_300_000)),
    ];

    for (case, (dl_dr, dl_freq)) in cases {
        let id = seed_group(&router, dl_dr, dl_freq).await;
        // Twice over: a cancel is idempotent, and neither call may create a slot.
        for attempt in 1..=2 {
            let (status, body) = cancel_session(&router, &id).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {case:?} attempt {attempt}: cancelling expected 204, got {status} {body}"
            );
            let session = session_block(&router, case, &id).await;
            assert_eq!(
                (session["DlDr"].clone(), session["DlFreq"].clone()),
                (json!(dl_dr), json!(dl_freq)),
                "case {case:?} attempt {attempt}: expected the group's own channel, got \
                 {session}"
            );
            for member in SCHEDULE_MEMBERS {
                assert!(
                    session.get(member).is_none(),
                    "case {case:?} attempt {attempt}: a group that never ran a session must \
                     report no {member}, got {session}"
                );
            }
        }
    }
}

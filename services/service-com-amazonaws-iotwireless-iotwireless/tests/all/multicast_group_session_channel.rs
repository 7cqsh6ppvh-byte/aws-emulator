// SPDX-License-Identifier: CC0-1.0

//! The CHANNEL `GetMulticastGroupSession` reports for a multicast group, end to end over
//! HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with
//! a signed `http::Request` — so what is asserted is what an SDK client sees, not a
//! handler return value.
//!
//! The rule under test, asserted over a SET of groups rather than one recorded request:
//! the session read and the group read answer about ONE channel, so
//! `GetMulticastGroupSession`'s `LoRaWAN.DlDr`/`.DlFreq` are always the very values
//! `GetMulticastGroup` reports under `LoRaWAN.DefaultSessionParameters` for the same group
//! — the group's own plan while no session is scheduled (freshly created, and again after
//! a cancel) and the accepted session's channel while one stands. The SCHEDULE's own
//! members (`SessionStartTime`, `SessionTimeout`, `PingSlotPeriod`) belong to the session
//! SLOT an accepted start creates: absent while no start has ever been accepted, the
//! scheduled plan's while a session stands, and CLEARED once a cancel has taken the session
//! out of the slot.
//!
//! The cases span every modelled `SupportedRfRegion` (so the channel each regional plan
//! derives is exercised, not one region's), both ends of the published `DlDr`/`DlFreq`
//! ranges for a group that states its own plan, and a group that states neither a region
//! nor a plan — which has no channel to report, so both reads report none and the equality
//! still holds.

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE wire harness this crate's suites share, and the router the group suite builds.
use super::destination_and_wireless_device_lifecycle::call;
use super::multicast_group_lifecycle::{date_time_in, router_with_engine};

/// `SupportedRfRegion`'s modelled values — the model-generated constant, so the suite and
/// the service cannot drift apart.
const RF_REGIONS: &[&str] =
    service_com_amazonaws_iotwireless_iotwireless::ops::types::SUPPORTED_RF_REGION_VALUES;

/// `DefaultSessionParametersMulticast`'s published ranges.
/// Source: `smithy_query(query="shape", shape="DefaultSessionParametersMulticast")`.
const DL_DR_MIN: i64 = 0;
const DL_DR_MAX: i64 = 15;
const DL_FREQ_MIN: i64 = 100_000_000;
const DL_FREQ_MAX: i64 = 1_000_000_000;

/// The members of the session block that belong to the SCHEDULE rather than to the channel:
/// reported only where the group holds a session slot to report one from.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SCHEDULE_MEMBERS: &[&str] = &["SessionStartTime", "SessionTimeout", "PingSlotPeriod"];

/// What a CLEARED session slot reports in place of a schedule — the values the service
/// publishes, so the suite asserts what it declares rather than numbers copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    MULTICAST_SESSION_CLEARED_START_TIME_SECS, MULTICAST_SESSION_CLEARED_TIMEOUT,
};

fn router() -> MultiServiceRouter {
    router_with_engine().0
}

/// Create a group from `lorawan` and return its `Id`.
async fn create_group(router: &MultiServiceRouter, case: &str, lorawan: Value) -> String {
    let (status, created) = call(
        router,
        Method::POST,
        "/multicast-groups",
        Some(json!({ "Name": format!("channel-{case}"), "LoRaWAN": lorawan })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "case {case:?}: creating the group expected 201, got {status} {created}"
    );
    created["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create must mint an Id, got {created}"))
        .to_string()
}

/// The channel the GROUP reader reports: `LoRaWAN.DefaultSessionParameters`.
async fn group_channel(router: &MultiServiceRouter, case: &str, id: &str) -> (Value, Value) {
    let (status, fetched) = call(router, Method::GET, &format!("/multicast-groups/{id}"), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: reading the group expected 200, got {status} {fetched}"
    );
    let parameters = &fetched["LoRaWAN"]["DefaultSessionParameters"];
    (
        parameters["DlDr"].clone(),
        parameters["DlFreq"].clone(),
    )
}

/// The session reader's block for `id`.
async fn session_block(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, read) = call(
        router,
        Method::GET,
        &format!("/multicast-groups/{id}/session"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: the session read expected 200, got {status} {read}"
    );
    read["LoRaWAN"].clone()
}

/// The two reads of one group must agree on its channel, and `which` says which state the
/// group is in so a failure names it.
async fn assert_reads_agree(router: &MultiServiceRouter, case: &str, which: &str, id: &str) -> Value {
    let (group_dl_dr, group_dl_freq) = group_channel(router, case, id).await;
    let session = session_block(router, case, id).await;
    assert_eq!(
        (
            session["DlDr"].clone(),
            session["DlFreq"].clone()
        ),
        (group_dl_dr.clone(), group_dl_freq.clone()),
        "case {case:?} ({which}): the session read must report the channel the group read \
         reports, expected ({group_dl_dr}, {group_dl_freq}), got {session}"
    );
    session
}

/// A group holding NO session reports its own downlink channel out of the session read —
/// the very values its own reader reports as `DefaultSessionParameters` — and none of the
/// schedule's members, both before any session is scheduled and again after a cancel.
#[tokio::test]
async fn the_session_read_reports_the_group_channel_when_no_session_is_scheduled() {
    let router = router();

    // (case, the LoRaWAN block the create carries) — one row per modelled RF region, so
    // every regional plan's derived channel is read back, plus the rows that state a plan
    // at both ends of its published ranges and the row that states nothing at all.
    let mut cases: Vec<(String, Value)> = RF_REGIONS
        .iter()
        .map(|region| {
            (
                format!("the plan derived from {region}"),
                json!({ "RfRegion": region, "DlClass": "ClassC" }),
            )
        })
        .collect();
    cases.push((
        "a plan stated at the floor of its ranges".to_string(),
        json!({
            "RfRegion": "US915",
            "DlClass": "ClassC",
            "DefaultSessionParameters": { "DlDr": DL_DR_MIN, "DlFreq": DL_FREQ_MIN },
        }),
    ));
    cases.push((
        "a plan stated at the ceiling of its ranges".to_string(),
        json!({
            "RfRegion": "EU868",
            "DlClass": "ClassB",
            "DefaultSessionParameters": { "DlDr": DL_DR_MAX, "DlFreq": DL_FREQ_MAX },
        }),
    ));
    cases.push((
        "a group that states neither a region nor a plan".to_string(),
        json!({}),
    ));

    for (case, lorawan) in cases {
        let id = create_group(&router, &case, lorawan).await;

        // Freshly created: no session has ever been scheduled on this group.
        let session = assert_reads_agree(&router, &case, "freshly created", &id).await;
        for member in SCHEDULE_MEMBERS {
            assert!(
                session.get(member).is_none(),
                "case {case:?} (freshly created): a group holding no session must report no \
                 {member}, got {session}"
            );
        }

        // A cancel on a group that holds no session is accepted and leaves it in that same
        // state — no session was ever accepted for it, so there is no slot to clear — which
        // is the state the recorded cancel-then-verify flow reads the channel in.
        let (status, body) = call(
            &router,
            Method::DELETE,
            &format!("/multicast-groups/{id}/session"),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: cancelling a group with no session expected 204, got {status} \
             {body}"
        );
        let session = assert_reads_agree(&router, &case, "after a cancel", &id).await;
        for member in SCHEDULE_MEMBERS {
            assert!(
                session.get(member).is_none(),
                "case {case:?} (after a cancel): a cancelled session must leave no {member} \
                 to report, got {session}"
            );
        }
    }
}

/// While a session STANDS, both reads report that session's channel, and the session read
/// adds the schedule's own members; once it is cancelled, both reports fall back to the
/// group's own plan together. The equality of the two reads therefore holds in every state
/// a group's session slot can be in.
#[tokio::test]
async fn the_two_reads_agree_through_a_session_being_scheduled_and_cancelled() {
    let router = router();

    // (case, the group's own plan, the session plan an accepted start carries)
    let cases: Vec<(&str, Value, Value)> = vec![
        (
            "a session whose channel differs from the group's own plan",
            json!({ "RfRegion": "US915", "DlClass": "ClassC" }),
            json!({ "DlDr": 8, "DlFreq": 923_300_000_i64, "SessionTimeout": 64 }),
        ),
        (
            "a session at the floor of the plan's ranges, with a ping slot",
            json!({
                "RfRegion": "EU868",
                "DlClass": "ClassB",
                "DefaultSessionParameters": { "DlDr": DL_DR_MAX, "DlFreq": DL_FREQ_MAX },
            }),
            json!({
                "DlDr": DL_DR_MIN,
                "DlFreq": DL_FREQ_MIN,
                "SessionTimeout": 60,
                "PingSlotPeriod": 32,
            }),
        ),
        (
            "a session whose channel equals the group's own plan",
            json!({
                "RfRegion": "AU915",
                "DlClass": "ClassC",
                "DefaultSessionParameters": { "DlDr": 9, "DlFreq": 923_300_000_i64 },
            }),
            json!({ "DlDr": 9, "DlFreq": 923_300_000_i64, "SessionTimeout": 172_800 }),
        ),
    ];

    for (case, own_plan, session_plan) in cases {
        let id = create_group(&router, case, own_plan).await;
        let (own_dl_dr, own_dl_freq) = group_channel(&router, case, &id).await;

        let mut lorawan = session_plan.clone();
        lorawan["SessionStartTime"] = json!(date_time_in(std::time::Duration::from_secs(45 * 60)));
        let (status, body) = call(
            &router,
            Method::PUT,
            &format!("/multicast-groups/{id}/session"),
            Some(json!({ "LoRaWAN": lorawan })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: scheduling the session expected 204, got {status} {body}"
        );

        let session = assert_reads_agree(&router, case, "with a session scheduled", &id).await;
        assert_eq!(
            (session["DlDr"].clone(), session["DlFreq"].clone()),
            (
                session_plan["DlDr"].clone(),
                session_plan["DlFreq"].clone()
            ),
            "case {case:?}: a scheduled session must shadow the group's own channel, got \
             {session}"
        );
        assert_eq!(
            session["SessionTimeout"],
            session_plan["SessionTimeout"],
            "case {case:?}: expected the scheduled SessionTimeout, got {session}"
        );
        assert!(
            session.get("SessionStartTime").is_some(),
            "case {case:?}: a scheduled session must report the instant it opens at, got \
             {session}"
        );
        assert_eq!(
            session.get("PingSlotPeriod").unwrap_or(&Value::Null),
            session_plan.get("PingSlotPeriod").unwrap_or(&Value::Null),
            "case {case:?}: PingSlotPeriod is reported only where the session carries one, \
             got {session}"
        );

        let (status, body) = call(
            &router,
            Method::DELETE,
            &format!("/multicast-groups/{id}/session"),
            None,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "case {case:?}: cancelling expected 204, got {status} {body}"
        );

        let session = assert_reads_agree(&router, case, "after the cancel", &id).await;
        assert_eq!(
            (session["DlDr"].clone(), session["DlFreq"].clone()),
            (own_dl_dr.clone(), own_dl_freq.clone()),
            "case {case:?}: a cancelled session must hand the group's own channel back, \
             expected ({own_dl_dr}, {own_dl_freq}), got {session}"
        );
        // The slot the accepted start created stays, CLEARED: no instant, the shortest
        // session the model admits, and no ping slot.
        assert_eq!(
            session["SessionTimeout"],
            json!(MULTICAST_SESSION_CLEARED_TIMEOUT),
            "case {case:?}: a cleared slot reports the cleared session length, got {session}"
        );
        assert_eq!(
            session["SessionStartTime"].as_str(),
            aws_smithy_types::DateTime::from_secs(MULTICAST_SESSION_CLEARED_START_TIME_SECS)
                .fmt(aws_smithy_types::date_time::Format::DateTime)
                .ok()
                .as_deref(),
            "case {case:?}: a cleared slot reports the cleared start instant, got {session}"
        );
        assert!(
            session.get("PingSlotPeriod").is_none(),
            "case {case:?}: a cleared slot has no ping slot to report, got {session}"
        );
    }
}

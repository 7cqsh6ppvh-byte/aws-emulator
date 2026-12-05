// SPDX-License-Identifier: CC0-1.0

//! `GetMulticastGroupSession` as a REPORTING operation, end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rule under test, asserted over a SET of groups rather than one recorded request:
//! reading the session of a multicast group only REPORTS what the group holds, so repeating
//! the read answers identically and leaves everything a later caller sees exactly as it was
//! — the session slot the store holds, the group's own reader, and the store's population.
//! The only thing that may move a group on is the CLOCK: a scheduled session opens and
//! closes by itself, and the read neither brings that forward nor consumes it, so the slot
//! a closed session left behind is still there to be read and only the derived status
//! differs.
//!
//! The cases span every state one group's session slot can be in — none scheduled, one
//! waiting for its start instant, one open right now, one whose length has elapsed, and one
//! that was cancelled — and vary the group's own channel and the scheduled session's length
//! across those rows, because neither takes part in the rule. The two negative classes of
//! the addressed `Id` are rows too: a minted-form id the account does not hold, and an id
//! that is not in the minted form at all, each of which must also report rather than
//! change anything.
//!
//! The clock is driven rather than waited on: a session the service accepts must open at
//! least `MULTICAST_SESSION_MIN_LEAD` ahead, so a row that needs an OPEN or an elapsed
//! session schedules one the way a client does and then moves the stored start instant back
//! to the instant the handler compares the clock against. Nothing sleeps and nothing
//! asserts on elapsed time.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE wire harness this crate's suites share, and the multicast seeding helpers from the
// group suite.
use super::destination_and_wireless_device_lifecycle::{call, error_code};
use super::multicast_group_lifecycle::{
    cancel_session, date_time_in, get_session, router_with_engine, seed_group, start_session,
};

/// The lifecycle tokens and the schedule window the service declares, so the suite asserts
/// what the implementation publishes rather than values copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::{
    service_state, MULTICAST_GROUP_STATUS_IN_SESSION, MULTICAST_GROUP_STATUS_PENDING,
    MULTICAST_GROUP_STATUS_SESSION_WAITING, MULTICAST_SESSION_MIN_LEAD,
};

/// How many times each row reads the session: more than once, so a read that consumed or
/// moved anything would show up in the second or third answer.
const READS: usize = 3;

/// The members of the session block that belong to the SCHEDULE rather than to the group's
/// own channel, so they are reported exactly while a session is scheduled. `PingSlotPeriod`
/// is not among them: only a class-B session carries one, so its presence follows the
/// scheduled plan rather than the mere existence of a schedule.
/// Source: `smithy_query(query="shape", shape="LoRaWANMulticastSession")`.
const SCHEDULE_MEMBERS: &[&str] = &["SessionStartTime", "SessionTimeout"];

/// The whole session slot the store holds for `id`, and the lifecycle status stored beside
/// it — `None` for an id the store does not hold. Debug-rendered, so the comparison covers
/// every member of the stored record rather than the ones the reader happens to report.
fn stored_slot(engine: &Arc<engine::InMemoryEngine>, id: &str) -> Option<String> {
    let state = service_state(&**engine).expect("the iotwireless store");
    let store = state.lock();
    store
        .multicast_groups
        .get(id)
        .map(|held| format!("{:?}", (&held.status, &held.session)))
}

/// How many multicast groups the store holds, so a read that minted or dropped one shows up.
fn stored_group_count(engine: &Arc<engine::InMemoryEngine>) -> usize {
    let state = service_state(&**engine).expect("the iotwireless store");
    let store = state.lock();
    store.multicast_groups.len()
}

/// Move the session stored on `group` so that it OPENED `elapsed` ago.
///
/// The one step of the lifecycle a client cannot drive: the service accepts a start time only
/// at least [`MULTICAST_SESSION_MIN_LEAD`] ahead, so a session a row needs open (or already
/// closed) is scheduled over the wire and then re-based here against the clock the handler
/// reads.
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

/// The group's own reader, for the rows where the account holds the group.
async fn reported_group(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, fetched) = call(router, Method::GET, &format!("/multicast-groups/{id}"), None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "case {case:?}: reading the group expected 200, got {status} {fetched}"
    );
    fetched
}

/// What the session read must answer for a row, and how it is addressed.
enum Expected {
    /// The group is held: 200, with the lifecycle status its own reader reports and whether
    /// the group holds a session SLOT for a schedule to be reported from — one an accepted
    /// start created, whether the session in it still stands or a cancel has cleared it.
    Reported {
        status: &'static str,
        schedule_reported: bool,
    },
    /// A minted-form id the account does not hold: the modelled 404.
    NotFound,
    /// An id that is not in the form this service mints: refused as bad input.
    Malformed,
}

/// One row: how the group is brought into the state under test, and what the read must
/// answer for it.
struct ReadCase {
    case: &'static str,
    /// The group's own downlink channel, so no two rows share one.
    own_channel: (i64, i64),
    /// The session plan an accepted start carries, where the row schedules one.
    session: Option<Value>,
    /// How long ago that session opened, where the row moves it there.
    opened_ago: Option<Duration>,
    /// Whether the scheduled session is cancelled before the reads.
    cancel: bool,
    /// Whether the group is deleted before the reads.
    delete: bool,
    /// An id addressed INSTEAD of the seeded group's.
    addressed: Option<&'static str>,
    expected: Expected,
}

fn read_cases() -> Vec<ReadCase> {
    vec![
        ReadCase {
            case: "a group that holds no session at all",
            own_channel: (0, 100_000_000),
            session: None,
            opened_ago: None,
            cancel: false,
            delete: false,
            addressed: None,
            expected: Expected::Reported {
                status: MULTICAST_GROUP_STATUS_PENDING,
                schedule_reported: false,
            },
        },
        ReadCase {
            case: "a session waiting for its start instant",
            own_channel: (9, 925_100_000),
            session: Some(json!({ "DlDr": 8, "DlFreq": 923_300_000_i64, "SessionTimeout": 60 })),
            opened_ago: None,
            cancel: false,
            delete: false,
            addressed: None,
            expected: Expected::Reported {
                status: MULTICAST_GROUP_STATUS_SESSION_WAITING,
                schedule_reported: true,
            },
        },
        ReadCase {
            case: "a session that is open right now, with a class-B ping slot",
            own_channel: (15, 1_000_000_000),
            session: Some(json!({
                "DlDr": 11,
                "DlFreq": 923_900_000_i64,
                "SessionTimeout": 7_200,
                "PingSlotPeriod": 32,
            })),
            opened_ago: Some(Duration::from_secs(30)),
            cancel: false,
            delete: false,
            addressed: None,
            expected: Expected::Reported {
                status: MULTICAST_GROUP_STATUS_IN_SESSION,
                schedule_reported: true,
            },
        },
        ReadCase {
            case: "a session whose length has elapsed",
            own_channel: (4, 868_100_000),
            session: Some(json!({ "DlDr": 12, "DlFreq": 924_500_000_i64, "SessionTimeout": 60 })),
            opened_ago: Some(Duration::from_secs(60 + 30)),
            cancel: false,
            delete: false,
            addressed: None,
            expected: Expected::Reported {
                status: MULTICAST_GROUP_STATUS_PENDING,
                schedule_reported: true,
            },
        },
        ReadCase {
            case: "a session that was cancelled",
            own_channel: (7, 923_200_000),
            session: Some(json!({
                "DlDr": 13,
                "DlFreq": 925_700_000_i64,
                "SessionTimeout": 172_800,
            })),
            opened_ago: None,
            cancel: true,
            delete: false,
            addressed: None,
            expected: Expected::Reported {
                status: MULTICAST_GROUP_STATUS_PENDING,
                schedule_reported: true,
            },
        },
        ReadCase {
            case: "a minted-form id the account does not hold",
            own_channel: (9, 925_100_000),
            session: None,
            opened_ago: None,
            cancel: false,
            delete: false,
            addressed: Some("00000000-0000-4000-8000-0000000000cc"),
            expected: Expected::NotFound,
        },
        ReadCase {
            case: "the id of a group that carried a session and was deleted",
            own_channel: (9, 925_100_000),
            session: Some(json!({ "DlDr": 8, "DlFreq": 923_300_000_i64, "SessionTimeout": 64 })),
            opened_ago: None,
            cancel: false,
            delete: true,
            addressed: None,
            expected: Expected::NotFound,
        },
        ReadCase {
            case: "an id that is not in the form this service mints",
            own_channel: (9, 925_100_000),
            session: None,
            opened_ago: None,
            cancel: false,
            delete: false,
            addressed: Some("not-a-group"),
            expected: Expected::Malformed,
        },
    ]
}

/// Repeating the session read answers identically in every state a group's session slot can
/// be in, and changes nothing a later caller sees: the stored slot, the group's own reader
/// and the store's population are all exactly what they were before the reads.
#[tokio::test]
async fn reading_a_multicast_group_session_reports_without_changing_anything() {
    let (router, engine) = router_with_engine();

    for row in read_cases() {
        let case = row.case;
        let (dl_dr, dl_freq) = row.own_channel;
        let seeded = seed_group(&router, dl_dr, dl_freq).await;

        if let Some(plan) = row.session.clone() {
            let mut lorawan = plan;
            lorawan["SessionStartTime"] =
                json!(date_time_in(MULTICAST_SESSION_MIN_LEAD + Duration::from_secs(600)));
            let (status, body) = start_session(&router, &seeded, lorawan).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {case:?}: scheduling the session expected 204, got {status} {body}"
            );
        }
        if let Some(elapsed) = row.opened_ago {
            opened_ago(&engine, &seeded, elapsed);
        }
        if row.cancel {
            let (status, body) = cancel_session(&router, &seeded).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {case:?}: cancelling expected 204, got {status} {body}"
            );
        }
        if row.delete {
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
                "case {case:?}: deleting the group expected 204, got {status} {body}"
            );
        }
        let id = row.addressed.map_or(seeded, str::to_string);

        let slot_before = stored_slot(&engine, &id);
        let count_before = stored_group_count(&engine);

        // The SAME read, several times over: every answer must be the first one.
        let mut answers: Vec<(StatusCode, Value)> = Vec::new();
        for attempt in 0..READS {
            let (status, body) = get_session(&router, &id).await;
            match row.expected {
                Expected::Reported {
                    status: lifecycle,
                    schedule_reported,
                } => {
                    assert_eq!(
                        status,
                        StatusCode::OK,
                        "case {case:?} attempt {attempt}: expected 200, got {status} {body}"
                    );
                    let session = body["LoRaWAN"].clone();
                    // The channel is the group's, which a group always has, so it is
                    // reported in every state its session slot can be in.
                    assert!(
                        session["DlDr"].is_i64() && session["DlFreq"].is_i64(),
                        "case {case:?} attempt {attempt}: the read must report the group's \
                         downlink channel, got {session}"
                    );
                    for member in SCHEDULE_MEMBERS {
                        assert_eq!(
                            session.get(member).is_some(),
                            schedule_reported,
                            "case {case:?} attempt {attempt}: expected {member} reported = \
                             {schedule_reported}, got {session}"
                        );
                    }
                    // The class-B member is reported exactly where a STANDING schedule
                    // carries one: a slot a cancel cleared holds no ping slot either.
                    let expects_ping_slot = schedule_reported
                        && !row.cancel
                        && row
                            .session
                            .as_ref()
                            .is_some_and(|plan| plan.get("PingSlotPeriod").is_some());
                    assert_eq!(
                        session.get("PingSlotPeriod").is_some(),
                        expects_ping_slot,
                        "case {case:?} attempt {attempt}: expected PingSlotPeriod reported = \
                         {expects_ping_slot}, got {session}"
                    );
                    // The read is not what decides the group's lifecycle state: its own
                    // reader reports the state the clock implies, before and after.
                    let group = reported_group(&router, case, &id).await;
                    assert_eq!(
                        group["Status"].as_str(),
                        Some(lifecycle),
                        "case {case:?} attempt {attempt}: expected the group's reader to \
                         report {lifecycle}, got {group}"
                    );
                }
                Expected::NotFound => {
                    assert_eq!(
                        status,
                        StatusCode::NOT_FOUND,
                        "case {case:?} attempt {attempt}: expected 404 for {id}, got {status} \
                         {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "ResourceNotFoundException",
                        "case {case:?} attempt {attempt}: expected ResourceNotFoundException, \
                         got {body}"
                    );
                    assert_eq!(
                        (body["ResourceId"].as_str(), body["ResourceType"].as_str()),
                        (Some(id.as_str()), Some("MulticastGroup")),
                        "case {case:?} attempt {attempt}: expected the refusal to name the \
                         addressed group, got {body}"
                    );
                }
                Expected::Malformed => {
                    assert_eq!(
                        status,
                        StatusCode::BAD_REQUEST,
                        "case {case:?} attempt {attempt}: expected 400 for {id}, got {status} \
                         {body}"
                    );
                    assert_eq!(
                        error_code(&body),
                        "ValidationException",
                        "case {case:?} attempt {attempt}: expected ValidationException, got \
                         {body}"
                    );
                }
            }
            answers.push((status, body));
        }

        for (attempt, answer) in answers.iter().enumerate().skip(1) {
            assert_eq!(
                answer, &answers[0],
                "case {case:?}: read {attempt} must answer exactly what the first read \
                 answered, got {answer:?} after {:?}",
                answers[0]
            );
        }

        // Nothing the reads touched moved: the stored session slot is the one the clock left
        // (a closed session is still on record, because the read neither consumed nor
        // expired it), and no group was minted or dropped.
        assert_eq!(
            stored_slot(&engine, &id),
            slot_before,
            "case {case:?}: reading the session must leave the stored session slot exactly \
             as it was, before {slot_before:?}"
        );
        assert_eq!(
            stored_group_count(&engine),
            count_before,
            "case {case:?}: reading a session must neither mint nor drop a group"
        );
    }
}
